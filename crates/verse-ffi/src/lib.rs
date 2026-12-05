//! C interface to the Verse node, used by the Flutter app through dart:ffi.
//!
//! To keep the boundary small and hard to misuse there are only four
//! functions. Every request and reply is a JSON string:
//!
//! ```text
//! verse_open(path, key_hex, &err) -> handle
//! verse_call(handle, "{\"op\":\"send_text\",\"peer\":\"…\",\"text\":\"hi\"}") -> reply
//! verse_free(reply)
//! verse_close(handle)
//! ```
//!
//! Every reply has `ok` (the result) or `error`, plus `outputs` (bytes the
//! app must hand to the Bluetooth module) and `events` (things to show).

use std::ffi::{c_char, CStr, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use serde::Deserialize;
use serde_json::{json, Value};
use verse_core::{safety_number, PublicIdentity, MAILBOX_PERIOD_MS};
use verse_net::{Net, NetEvent};
use verse_node::{Event, FileState, FileTarget, Node, NodeError, OutgoingFile};
use verse_store::{
    ChannelPost, Contact, ContactState, Group, Message, MessageStatus, Store, StoreKey,
};

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn peer_hex(p: &PublicIdentity) -> String {
    hex::encode([p.sign.as_slice(), p.dh.as_slice()].concat())
}

fn parse_peer(s: &str) -> Result<PublicIdentity, String> {
    let b = hex::decode(s).map_err(|_| "bad peer id".to_string())?;
    if b.len() != 64 {
        return Err("bad peer id".into());
    }
    let mut sign = [0u8; 32];
    let mut dh = [0u8; 32];
    sign.copy_from_slice(&b[..32]);
    dh.copy_from_slice(&b[32..]);
    Ok(PublicIdentity { sign, dh })
}

fn status_str(s: MessageStatus) -> &'static str {
    match s {
        MessageStatus::Queued => "queued",
        MessageStatus::Sent => "sent",
        MessageStatus::Delivered => "delivered",
        MessageStatus::Received => "received",
    }
}

fn file_state_str(s: FileState) -> &'static str {
    match s {
        FileState::Transferring => "transferring",
        FileState::Complete => "complete",
        FileState::Failed => "failed",
    }
}

fn message_json(store: &Store, m: &Message) -> Value {
    let file = m
        .file
        .and_then(|id| store.file(&id).ok().flatten())
        .map(|f| {
            json!({
                "id": hex::encode(f.id),
                "name": f.name,
                "mime": f.mime,
                "size": f.size,
                "path": f.path,
                "thumb": f.thumb.map(|t| B64.encode(t)),
                "done": f.done,
                "total": f.chunks,
                "state": file_state_str(f.state),
            })
        });
    json!({
        "id": m.id,
        "peer": peer_hex(&m.peer),
        "outgoing": m.outgoing,
        "text": String::from_utf8_lossy(&m.body),
        "at": m.at,
        "status": status_str(m.status),
        "group": m.group.map(hex::encode),
        "file": file,
    })
}

fn post_json(p: &ChannelPost) -> Value {
    json!({ "seq": p.seq, "at": p.at, "text": p.text })
}

fn parse_group(s: &str) -> Result<[u8; 16], String> {
    hex::decode(s)
        .ok()
        .and_then(|b| b.try_into().ok())
        .ok_or_else(|| "bad group id".to_string())
}

fn avatar_from(v: Option<String>) -> Result<Option<Vec<u8>>, String> {
    v.filter(|s| !s.is_empty())
        .map(|s| B64.decode(s).map_err(|_| "bad picture".to_string()))
        .transpose()
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Request {
    Me,
    SetName {
        name: String,
    },
    /// Name, "about me" and picture (base64 JPEG, or null to remove it).
    SetProfile {
        name: String,
        #[serde(default)]
        about: String,
        avatar: Option<String>,
    },
    AcceptContact {
        peer: String,
    },
    /// Show our card to the phone held next to ours on `link`.
    TouchOffer {
        link: u64,
        #[serde(default)]
        accept: bool,
    },
    /// Exchange contacts with `peer`, whose card came by touch.
    TouchAccept {
        peer: String,
    },
    Groups,
    CreateGroup {
        name: String,
        members: Vec<String>,
    },
    AddGroupMembers {
        group: String,
        members: Vec<String>,
    },
    LeaveGroup {
        group: String,
    },
    GroupMessages {
        group: String,
        before: Option<i64>,
        limit: Option<u32>,
    },
    SendGroupText {
        group: String,
        text: String,
    },
    ChannelPosts {
        before: Option<u64>,
        limit: Option<u32>,
    },
    PostChannel {
        text: String,
    },
    /// The creator's secret channel key, hex.
    ImportChannelKey {
        key: String,
    },
    /// Make a channel key on this device; returns its public half, hex.
    CreateChannelKey,
    AddContact {
        card: String,
    },
    RemoveContact {
        peer: String,
    },
    Contacts,
    Messages {
        peer: String,
        before: Option<i64>,
        limit: Option<u32>,
    },
    SendText {
        peer: String,
        text: String,
    },
    SendSignal {
        peer: String,
        data: String,
    },
    /// Send a file to a contact (`peer`) or a group (`group`). `path` is
    /// where it is now; Verse copies it. `thumb` is a small base64 JPEG.
    SendFile {
        peer: Option<String>,
        group: Option<String>,
        path: String,
        name: Option<String>,
        #[serde(default)]
        mime: String,
        thumb: Option<String>,
        /// `path` is a temporary copy Verse may move.
        #[serde(default)]
        take: bool,
    },
    LinkUp {
        link: u64,
        mtu: usize,
        initiator: bool,
    },
    LinkMtu {
        link: u64,
        mtu: usize,
    },
    LinkDown {
        link: u64,
    },
    LinkData {
        link: u64,
        data: String,
    },
    Tick,
    Poll,
    /// Go online: join the DHT and look for contacts over the internet.
    NetStart {
        #[serde(default)]
        listen: Vec<String>,
        #[serde(default)]
        bootstrap: Vec<String>,
        /// Treat local addresses as reachable (tests, one-room setups).
        #[serde(default)]
        local: bool,
        /// DNS servers of the active network (phones).
        #[serde(default)]
        dns: Vec<String>,
    },
    NetStop,
    /// Diagnostics for the internet connection.
    NetInfo,
}

/// Link ids of internet links start here (Bluetooth and Wi‑Fi use lower ones).
pub const NET_FIRST_LINK: u64 = 1 << 40;
/// Largest piece the node writes to an internet link.
const NET_MTU: usize = 60_000;

/// The node plus JSON glue. Usable from Rust directly (tests, desktop).
pub struct Api {
    node: Node,
    net: Option<Net>,
    net_events: Vec<Value>,
}

impl Api {
    pub fn open(path: &Path, key_hex: &str) -> Result<Self, String> {
        let key = hex::decode(key_hex.trim()).map_err(|_| "key must be hex".to_string())?;
        let key: [u8; 32] = key
            .try_into()
            .map_err(|_| "key must be 32 bytes".to_string())?;
        let node =
            Node::open(path, &StoreKey::from_bytes(key), now_ms()).map_err(|e| e.to_string())?;
        Ok(Api {
            node,
            net: None,
            net_events: Vec::new(),
        })
    }

    /// Handle one JSON request and return the JSON reply.
    pub fn call(&mut self, request: &str) -> String {
        let now = now_ms();
        self.pump_net(now);
        let result = serde_json::from_str::<Request>(request)
            .map_err(|e| format!("bad request: {e}"))
            .and_then(|r| self.handle(r, now).map_err(|e| e.to_string()));
        let mut reply = match result {
            Ok(v) => json!({ "ok": v }),
            Err(e) => json!({ "error": e }),
        };
        let mut outputs = Vec::new();
        while let Some(o) = self.node.poll_output() {
            match &self.net {
                Some(net) if o.link >= NET_FIRST_LINK => net.send(o.link, o.data),
                _ => outputs.push(json!({ "link": o.link, "data": B64.encode(&o.data) })),
            }
        }
        let raw: Vec<Event> = std::iter::from_fn(|| self.node.poll_event()).collect();
        let mut events: Vec<Value> = raw
            .iter()
            .map(|e| event_json(self.node.store(), e))
            .collect();
        events.append(&mut self.net_events);
        reply["outputs"] = Value::Array(outputs);
        reply["events"] = Value::Array(events);
        reply.to_string()
    }

    /// Feed what arrived from the internet into the node.
    fn pump_net(&mut self, now: i64) {
        let Some(net) = &self.net else { return };
        while let Some(ev) = net.try_recv() {
            match ev {
                NetEvent::LinkUp { link, initiator } => {
                    let _ = self.node.link_up(link, NET_MTU, initiator);
                }
                NetEvent::LinkData { link, data } => {
                    if self.node.link_data(link, &data, now).is_err() {
                        net.close(link);
                    }
                }
                NetEvent::LinkDown { link } => self.node.link_down(link),
                NetEvent::Status(s) => self.net_events.push(json!({
                    "type": "net",
                    "connected": s.connected,
                    "relays": s.relays,
                    "reachable": s.reachable,
                })),
            }
        }
    }

    /// Tell the network which mailboxes to announce and look up.
    fn update_net(&self, now: i64) -> Result<(), ApiError> {
        let Some(net) = &self.net else { return Ok(()) };
        let today = (now.max(0) / MAILBOX_PERIOD_MS) as u64;
        let me = self.node.identity();
        // Yesterday and tomorrow too, in case clocks disagree around midnight.
        net.announce(
            [today.saturating_sub(1), today, today + 1]
                .iter()
                .map(|d| me.mailbox(*d))
                .collect(),
        );
        let connected = self.node.connected_peers();
        let wants = self
            .node
            .store()
            .contacts()?
            .into_iter()
            .filter(|c| !connected.contains(&c.identity))
            .map(|c| c.identity.mailbox(today))
            .collect();
        net.want(wants);
        Ok(())
    }

    fn contact_json(&self, c: &Contact) -> Result<Value, ApiError> {
        let last = self.node.store().last_message(&c.identity)?;
        Ok(json!({
            "id": peer_hex(&c.identity),
            "name": c.name,
            "about": c.about,
            "avatar": c.avatar.as_ref().map(|a| B64.encode(a)),
            "request": c.state == ContactState::Request,
            "added_at": c.added_at,
            "safety_number": safety_number(&self.node.identity(), &c.identity),
            "last": last.as_ref().map(|m| message_json(self.node.store(), m)),
        }))
    }

    fn group_json(&self, g: &Group) -> Result<Value, ApiError> {
        let store = self.node.store();
        let me = self.node.identity();
        let mut members = Vec::new();
        for m in &g.members {
            let name = if *m == me {
                store.profile_name()?.unwrap_or_default()
            } else {
                store.contact(m)?.map(|c| c.name).unwrap_or_default()
            };
            members.push(json!({ "id": peer_hex(m), "name": name }));
        }
        let last = store.last_group_message(&g.id)?;
        Ok(json!({
            "id": hex::encode(g.id),
            "name": g.name,
            "owner": peer_hex(&g.owner),
            "mine": g.owner == me,
            "members": members,
            "created_at": g.created_at,
            "last": last.as_ref().map(|m| message_json(self.node.store(), m)),
        }))
    }

    fn peers(list: &[String]) -> Result<Vec<PublicIdentity>, ApiError> {
        Ok(list
            .iter()
            .map(|p| parse_peer(p))
            .collect::<Result<Vec<_>, _>>()?)
    }

    fn handle(&mut self, req: Request, now: i64) -> Result<Value, ApiError> {
        Ok(match req {
            Request::Me => {
                let p = self.node.profile()?;
                json!({
                    "id": peer_hex(&self.node.identity()),
                    "name": self.node.store().profile_name()?,
                    "about": p.about,
                    "avatar": p.avatar.as_ref().map(|a| B64.encode(a)),
                    "card": self.node.my_card()?,
                    "channel_owner": self.node.is_channel_owner()?,
                    "channel_key": self.node.channel_public()?.map(hex::encode),
                })
            }
            Request::SetName { name } => {
                self.node.set_name(&name, now)?;
                Value::Null
            }
            Request::SetProfile {
                name,
                about,
                avatar,
            } => {
                self.node
                    .set_profile(&name, &about, avatar_from(avatar)?, now)?;
                Value::Null
            }
            Request::AddContact { card } => {
                let c = self.node.add_contact(&card, now)?;
                self.contact_json(&c)?
            }
            Request::TouchOffer { link, accept } => {
                self.node.send_touch(link, accept)?;
                Value::Null
            }
            Request::TouchAccept { peer } => {
                let c = self.node.touch_accept(&parse_peer(&peer)?, now)?;
                self.contact_json(&c)?
            }
            Request::AcceptContact { peer } => {
                self.node.accept_contact(&parse_peer(&peer)?)?;
                Value::Null
            }
            Request::Groups => {
                let list = self.node.store().groups()?;
                Value::Array(
                    list.iter()
                        .map(|g| self.group_json(g))
                        .collect::<Result<_, _>>()?,
                )
            }
            Request::CreateGroup { name, members } => {
                let g = self
                    .node
                    .create_group(&name, &Self::peers(&members)?, now)?;
                self.group_json(&g)?
            }
            Request::AddGroupMembers { group, members } => {
                let g = self.node.add_group_members(
                    &parse_group(&group)?,
                    &Self::peers(&members)?,
                    now,
                )?;
                self.group_json(&g)?
            }
            Request::LeaveGroup { group } => {
                self.node.leave_group(&parse_group(&group)?, now)?;
                Value::Null
            }
            Request::GroupMessages {
                group,
                before,
                limit,
            } => {
                let list = self.node.store().group_messages(
                    &parse_group(&group)?,
                    before,
                    limit.unwrap_or(50).min(500),
                )?;
                Value::Array(
                    list.iter()
                        .map(|m| message_json(self.node.store(), m))
                        .collect(),
                )
            }
            Request::SendGroupText { group, text } => {
                json!(self
                    .node
                    .send_group_text(&parse_group(&group)?, &text, now)?)
            }
            Request::ChannelPosts { before, limit } => {
                let list = self
                    .node
                    .store()
                    .channel_posts(before, limit.unwrap_or(50).min(500))?;
                Value::Array(list.iter().map(post_json).collect())
            }
            Request::PostChannel { text } => post_json(&self.node.post_to_channel(&text, now)?),
            Request::CreateChannelKey => json!(hex::encode(self.node.create_channel_key()?)),
            Request::ImportChannelKey { key } => {
                let seed: [u8; 32] = hex::decode(key.trim())
                    .ok()
                    .and_then(|b| b.try_into().ok())
                    .ok_or_else(|| ApiError("key must be 64 hex digits".into()))?;
                self.node.import_channel_key(seed)?;
                Value::Null
            }
            Request::RemoveContact { peer } => {
                self.node.remove_contact(&parse_peer(&peer)?)?;
                Value::Null
            }
            Request::Contacts => {
                let list = self.node.store().contacts()?;
                Value::Array(
                    list.iter()
                        .filter(|c| c.state != ContactState::Hidden)
                        .map(|c| self.contact_json(c))
                        .collect::<Result<_, _>>()?,
                )
            }
            Request::Messages {
                peer,
                before,
                limit,
            } => {
                let list = self.node.store().messages(
                    &parse_peer(&peer)?,
                    before,
                    limit.unwrap_or(50).min(500),
                )?;
                Value::Array(
                    list.iter()
                        .map(|m| message_json(self.node.store(), m))
                        .collect(),
                )
            }
            Request::SendText { peer, text } => {
                let id = self.node.send_text(&parse_peer(&peer)?, &text, now)?;
                json!(id)
            }
            Request::SendFile {
                peer,
                group,
                path,
                name,
                mime,
                thumb,
                take,
            } => {
                let to = match (peer, group) {
                    (Some(p), None) => FileTarget::Contact(parse_peer(&p)?),
                    (None, Some(g)) => FileTarget::Group(parse_group(&g)?),
                    _ => return Err(ApiError("give peer or group".into())),
                };
                let file = OutgoingFile {
                    path: path.into(),
                    name,
                    mime,
                    thumb: avatar_from(thumb)?,
                    take,
                };
                json!(self.node.send_file(to, file, now)?)
            }
            Request::SendSignal { peer, data } => {
                json!(self.node.send_signal(&parse_peer(&peer)?, &data, now)?)
            }
            Request::LinkUp {
                link,
                mtu,
                initiator,
            } => {
                self.node.link_up(link, mtu, initiator)?;
                Value::Null
            }
            Request::LinkMtu { link, mtu } => {
                self.node.link_mtu(link, mtu);
                Value::Null
            }
            Request::LinkDown { link } => {
                self.node.link_down(link);
                Value::Null
            }
            Request::LinkData { link, data } => {
                let bytes = B64
                    .decode(data)
                    .map_err(|_| ApiError("bad base64".into()))?;
                self.node.link_data(link, &bytes, now)?;
                Value::Null
            }
            Request::Tick => {
                self.node.tick(now)?;
                self.update_net(now)?;
                Value::Null
            }
            Request::Poll => Value::Null,
            Request::NetStart {
                listen,
                bootstrap,
                local,
                dns,
            } => {
                if self.net.is_none() {
                    let parse = |v: Vec<String>| {
                        v.iter()
                            .map(|a| a.parse().map_err(|_| ApiError(format!("bad address {a}"))))
                            .collect::<Result<Vec<_>, _>>()
                    };
                    let net = Net::start(verse_net::Config {
                        listen: parse(listen)?,
                        bootstrap: parse(bootstrap)?,
                        first_link: NET_FIRST_LINK,
                        dht_server: local,
                        trust_local: local,
                        // Skip anything unparsable (e.g. "fe80::1%wlan0").
                        dns: dns.iter().filter_map(|d| d.parse().ok()).collect(),
                        ..Default::default()
                    })
                    .map_err(|e| ApiError(e.to_string()))?;
                    self.net = Some(net);
                    self.update_net(now)?;
                }
                Value::Null
            }
            Request::NetInfo => match &self.net {
                None => json!({ "running": false }),
                Some(net) => {
                    let i = net.info();
                    json!({
                        "running": true,
                        "peer_id": i.peer_id,
                        "listen": i.listen,
                        "external": i.external,
                        "connected": i.connected,
                        "relays": i.relays,
                        "dns": i.dns,
                        "log": i.log,
                    })
                }
            },
            Request::NetStop => {
                if let Some(net) = self.net.take() {
                    drop(net);
                    for link in self.node.link_ids() {
                        if link >= NET_FIRST_LINK {
                            self.node.link_down(link);
                        }
                    }
                }
                Value::Null
            }
        })
    }
}

fn event_json(store: &Store, e: &Event) -> Value {
    match e {
        Event::PeerConnected {
            link,
            peer,
            is_contact,
        } => json!({
            "type": "peer_connected", "link": link, "peer": peer_hex(peer), "is_contact": is_contact,
        }),
        Event::PeerDisconnected { link, peer } => json!({
            "type": "peer_disconnected", "link": link, "peer": peer.as_ref().map(peer_hex),
        }),
        Event::MessageReceived(m) => {
            json!({ "type": "message", "message": message_json(store, m) })
        }
        Event::MessageStatus { id, status } => json!({
            "type": "status", "id": id, "status": status_str(*status),
        }),
        Event::ContactUpdated(p) => json!({ "type": "contact", "peer": peer_hex(p) }),
        Event::GroupUpdated(g) => json!({ "type": "group", "group": hex::encode(g) }),
        Event::ChannelPost(p) => json!({ "type": "channel_post", "post": post_json(p) }),
        Event::Signal { peer, data } => json!({
            "type": "signal", "peer": peer_hex(peer), "data": data,
        }),
        Event::FileProgress {
            message,
            done,
            total,
            state,
        } => json!({
            "type": "file", "message": message, "done": done, "total": total,
            "state": file_state_str(*state),
        }),
        Event::Touch {
            link,
            peer,
            name,
            about,
            avatar,
            accept,
            is_contact,
        } => json!({
            "type": "touch", "link": link, "peer": peer_hex(peer), "name": name,
            "about": about, "avatar": avatar.as_ref().map(|a| B64.encode(a)),
            "accept": accept, "is_contact": is_contact,
        }),
    }
}

struct ApiError(String);

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<NodeError> for ApiError {
    fn from(e: NodeError) -> Self {
        ApiError(e.to_string())
    }
}

impl From<verse_store::StoreError> for ApiError {
    fn from(e: verse_store::StoreError) -> Self {
        ApiError(e.to_string())
    }
}

impl From<String> for ApiError {
    fn from(e: String) -> Self {
        ApiError(e)
    }
}

// ---- C ABI ---------------------------------------------------------------

pub struct Handle(Mutex<Api>);

fn to_c(s: String) -> *mut c_char {
    CString::new(s.replace('\0', ""))
        .expect("no NUL bytes left")
        .into_raw()
}

/// # Safety
/// `ptr` must be NULL or a valid NUL-terminated string.
unsafe fn from_c<'a>(ptr: *const c_char) -> Option<&'a str> {
    if ptr.is_null() {
        return None;
    }
    CStr::from_ptr(ptr).to_str().ok()
}

/// Open the node. Returns NULL on failure and, if `err` is not NULL, stores
/// an error string there (free it with `verse_free`).
///
/// # Safety
/// `path` and `key_hex` must be valid NUL-terminated strings; `err` must be
/// NULL or point to writable memory.
#[no_mangle]
pub unsafe extern "C" fn verse_open(
    path: *const c_char,
    key_hex: *const c_char,
    err: *mut *mut c_char,
) -> *mut Handle {
    let result = catch_unwind(|| {
        let (Some(path), Some(key)) = (from_c(path), from_c(key_hex)) else {
            return Err("invalid arguments".to_string());
        };
        Api::open(Path::new(path), key)
    })
    .unwrap_or_else(|_| Err("internal error".into()));
    match result {
        Ok(api) => Box::into_raw(Box::new(Handle(Mutex::new(api)))),
        Err(e) => {
            if !err.is_null() {
                *err = to_c(e);
            }
            std::ptr::null_mut()
        }
    }
}

/// Run one JSON request. Always returns a string; free it with `verse_free`.
///
/// # Safety
/// `handle` must come from `verse_open` and not be closed; `request` must be
/// a valid NUL-terminated string.
#[no_mangle]
pub unsafe extern "C" fn verse_call(handle: *mut Handle, request: *const c_char) -> *mut c_char {
    if handle.is_null() {
        return to_c(json!({"error": "no handle"}).to_string());
    }
    let Some(req) = from_c(request) else {
        return to_c(json!({"error": "invalid request"}).to_string());
    };
    let h = &*handle;
    let reply = catch_unwind(AssertUnwindSafe(|| match h.0.lock() {
        Ok(mut api) => api.call(req),
        Err(_) => json!({"error": "node is broken after an earlier crash"}).to_string(),
    }))
    .unwrap_or_else(|_| json!({"error": "internal error"}).to_string());
    to_c(reply)
}

/// # Safety
/// `s` must be NULL or a string returned by this library, freed only once.
#[no_mangle]
pub unsafe extern "C" fn verse_free(s: *mut c_char) {
    if !s.is_null() {
        drop(CString::from_raw(s));
    }
}

/// # Safety
/// `handle` must be NULL or come from `verse_open`, closed only once.
#[no_mangle]
pub unsafe extern "C" fn verse_close(handle: *mut Handle) {
    if !handle.is_null() {
        drop(Box::from_raw(handle));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(api: &mut Api, req: Value) -> Value {
        serde_json::from_str(&api.call(&req.to_string())).unwrap()
    }

    fn deliver(from: &Value, to: &mut Api, link: u64) -> Vec<Value> {
        let mut events = vec![];
        for o in from["outputs"].as_array().unwrap().clone() {
            let r = call(
                to,
                json!({"op": "link_data", "link": link, "data": o["data"]}),
            );
            events.extend(r["events"].as_array().unwrap().clone());
            // Replies go back the other way; collected by the caller.
            assert!(r["error"].is_null(), "{r}");
            if !r["outputs"].as_array().unwrap().is_empty() {
                events.push(json!({"type": "_outputs", "reply": r}));
            }
        }
        events
    }

    #[test]
    fn chat_over_the_internet() {
        // A local stand-in for the public DHT. Its bootstrap entry is an
        // unreachable peer, which keeps it off the real network.
        let hub = Net::start(verse_net::Config {
            listen: vec!["/ip4/127.0.0.1/tcp/0".parse().unwrap()],
            bootstrap: vec![
                "/ip4/127.0.0.1/tcp/9/p2p/12D3KooWD3eckifWpRn9wQpMG9R9hX3sD158z7EqHWmweQAJU5SA"
                    .parse()
                    .unwrap(),
            ],
            dht_server: true,
            relay_server: true,
            trust_local: true,
            ..Default::default()
        })
        .unwrap();
        let hub_addr = loop {
            if let Some(a) = hub.listen_addrs().pop() {
                break format!("{a}/p2p/{}", hub.peer_id().unwrap());
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        };

        let dir = tempfile::tempdir().unwrap();
        let key = "22".repeat(32);
        let mut a = Api::open(&dir.path().join("a.db"), &key).unwrap();
        let mut b = Api::open(&dir.path().join("b.db"), &key).unwrap();
        let ma = call(&mut a, json!({"op": "me"}))["ok"].clone();
        let mb = call(&mut b, json!({"op": "me"}))["ok"].clone();
        call(&mut a, json!({"op": "add_contact", "card": mb["card"]}));
        call(&mut b, json!({"op": "add_contact", "card": ma["card"]}));
        for api in [&mut a, &mut b] {
            let r = call(
                api,
                json!({"op": "net_start", "listen": ["/ip4/127.0.0.1/tcp/0"],
                       "bootstrap": [hub_addr], "local": true}),
            );
            assert!(r["error"].is_null(), "{r}");
        }
        let info = call(&mut a, json!({"op": "net_info"}))["ok"].clone();
        assert_eq!(info["running"], true);
        assert!(!info["listen"].as_array().unwrap().is_empty(), "{info}");
        assert!(info["log"].as_array().unwrap()[0]
            .as_str()
            .unwrap()
            .contains("DHT"));
        let sent = call(
            &mut a,
            json!({"op": "send_text", "peer": mb["id"], "text": "из Ставрополя"}),
        );
        let msg_id = sent["ok"].clone();

        let end = std::time::Instant::now() + std::time::Duration::from_secs(90);
        let (mut got, mut delivered) = (false, false);
        while !(got && delivered) {
            assert!(std::time::Instant::now() < end, "no delivery over the net");
            std::thread::sleep(std::time::Duration::from_millis(200));
            for (api, mine) in [(&mut a, false), (&mut b, true)] {
                let r = call(api, json!({"op": "tick"}));
                assert!(r["outputs"].as_array().unwrap().is_empty());
                for e in r["events"].as_array().unwrap() {
                    if mine && e["type"] == "message" {
                        assert_eq!(e["message"]["text"], "из Ставрополя");
                        got = true;
                    }
                    if !mine
                        && e["type"] == "status"
                        && e["id"] == msg_id
                        && e["status"] == "delivered"
                    {
                        delivered = true;
                    }
                }
            }
        }
    }

    #[test]
    fn json_api_end_to_end() {
        let dir = tempfile::tempdir().unwrap();
        let key = "11".repeat(32);
        let mut a = Api::open(&dir.path().join("a.db"), &key).unwrap();
        let mut b = Api::open(&dir.path().join("b.db"), &key).unwrap();
        call(&mut a, json!({"op": "set_name", "name": "Аня"}));
        call(&mut b, json!({"op": "set_name", "name": "Боря"}));
        let ma = call(&mut a, json!({"op": "me"}))["ok"].clone();
        let mb = call(&mut b, json!({"op": "me"}))["ok"].clone();
        assert_eq!(ma["name"], "Аня");
        let c = call(&mut a, json!({"op": "add_contact", "card": mb["card"]}));
        assert_eq!(c["ok"]["name"], "Боря");
        call(&mut b, json!({"op": "add_contact", "card": ma["card"]}));
        assert_eq!(
            call(&mut a, json!({"op": "contacts"}))["ok"][0]["safety_number"],
            call(&mut b, json!({"op": "contacts"}))["ok"][0]["safety_number"]
        );

        // Link up and pump until quiet.
        call(
            &mut b,
            json!({"op": "link_up", "link": 7, "mtu": 100, "initiator": false}),
        );
        let mut from_a = vec![call(
            &mut a,
            json!({"op": "link_up", "link": 3, "mtu": 100, "initiator": true}),
        )];
        let mut from_b: Vec<Value> = vec![];
        let mut b_events = vec![];
        let mut a_events = vec![];
        let send = call(
            &mut a,
            json!({"op": "send_text", "peer": mb["id"], "text": "привет"}),
        );
        assert!(send["ok"].is_i64());
        from_a.push(send);
        for _ in 0..10 {
            for r in std::mem::take(&mut from_a) {
                for e in deliver(&r, &mut b, 7) {
                    if e["type"] == "_outputs" {
                        from_b.push(e["reply"].clone());
                    }
                    b_events.push(e);
                }
            }
            for r in std::mem::take(&mut from_b) {
                for e in deliver(&r, &mut a, 3) {
                    if e["type"] == "_outputs" {
                        from_a.push(e["reply"].clone());
                    }
                    a_events.push(e);
                }
            }
        }
        assert!(b_events
            .iter()
            .any(|e| e["type"] == "message" && e["message"]["text"] == "привет"));
        assert!(a_events
            .iter()
            .any(|e| e["type"] == "status" && e["status"] == "delivered"));
        let hist = call(&mut b, json!({"op": "messages", "peer": ma["id"]}));
        assert_eq!(hist["ok"][0]["text"], "привет");

        // A photo goes the same way, in pieces.
        let photo: Vec<u8> = (0..40_000u32).map(|i| (i % 253) as u8).collect();
        let src = dir.path().join("cat.jpg");
        std::fs::write(&src, &photo).unwrap();
        let send = call(
            &mut a,
            json!({"op": "send_file", "peer": mb["id"], "path": src.to_str().unwrap(),
                   "mime": "image/jpeg", "thumb": B64.encode([9u8; 4])}),
        );
        assert!(send["ok"].is_i64(), "{send}");
        from_a.push(send);
        b_events.clear();
        for _ in 0..20 {
            for r in std::mem::take(&mut from_a) {
                for e in deliver(&r, &mut b, 7) {
                    if e["type"] == "_outputs" {
                        from_b.push(e["reply"].clone());
                    }
                    b_events.push(e);
                }
            }
            for r in std::mem::take(&mut from_b) {
                for e in deliver(&r, &mut a, 3) {
                    if e["type"] == "_outputs" {
                        from_a.push(e["reply"].clone());
                    }
                }
            }
        }
        assert!(b_events
            .iter()
            .any(|e| e["type"] == "file" && e["state"] == "complete" && e["done"] == e["total"]));
        let hist = call(&mut b, json!({"op": "messages", "peer": ma["id"]}));
        let f = &hist["ok"][1]["file"];
        assert_eq!(f["name"], "cat.jpg");
        assert_eq!(f["mime"], "image/jpeg");
        assert_eq!(f["state"], "complete");
        assert_eq!(f["thumb"], B64.encode([9u8; 4]));
        assert_eq!(std::fs::read(f["path"].as_str().unwrap()).unwrap(), photo);
        let mine = call(&mut a, json!({"op": "messages", "peer": mb["id"]}));
        assert_eq!(mine["ok"][1]["status"], "delivered");
    }

    #[test]
    fn profile_is_kept_and_channel_needs_the_real_key() {
        let dir = tempfile::tempdir().unwrap();
        let key = "33".repeat(32);
        let path = dir.path().join("p.db");
        {
            let mut a = Api::open(&path, &key).unwrap();
            let r = call(
                &mut a,
                json!({"op": "set_profile", "name": "Миша", "about": "Создатель Verse",
                       "avatar": B64.encode([1u8, 2, 3])}),
            );
            assert!(r["error"].is_null(), "{r}");
            let r = call(
                &mut a,
                json!({"op": "import_channel_key", "key": "00".repeat(32)}),
            );
            assert!(r["error"].is_string());
            let r = call(&mut a, json!({"op": "post_channel", "text": "x"}));
            assert!(r["error"].is_string());
        }
        let mut a = Api::open(&path, &key).unwrap();
        let me = call(&mut a, json!({"op": "me"}))["ok"].clone();
        assert_eq!(me["name"], "Миша");
        assert_eq!(me["about"], "Создатель Verse");
        assert_eq!(me["avatar"], B64.encode([1u8, 2, 3]));
        assert_eq!(me["channel_owner"], false);
        let made = call(&mut a, json!({"op": "create_channel_key"}))["ok"].clone();
        assert_eq!(made.as_str().unwrap().len(), 64);
        let me = call(&mut a, json!({"op": "me"}))["ok"].clone();
        assert_eq!(me["channel_key"], made);
        assert_eq!(call(&mut a, json!({"op": "groups"}))["ok"], json!([]));
        assert_eq!(
            call(&mut a, json!({"op": "channel_posts"}))["ok"],
            json!([])
        );
    }

    #[test]
    fn errors_are_reported_not_thrown() {
        let dir = tempfile::tempdir().unwrap();
        let mut a = Api::open(&dir.path().join("a.db"), &"22".repeat(32)).unwrap();
        assert!(call(&mut a, json!({"op": "nope"}))["error"].is_string());
        assert!(call(
            &mut a,
            json!({"op": "send_text", "peer": "zz", "text": "x"})
        )["error"]
            .is_string());
        assert!(Api::open(&dir.path().join("a.db"), &"33".repeat(32)).is_err());
        assert!(Api::open(&dir.path().join("b.db"), "abc").is_err());
    }

    #[test]
    fn c_abi_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let path = CString::new(dir.path().join("c.db").to_str().unwrap()).unwrap();
        let key = CString::new("44".repeat(32)).unwrap();
        unsafe {
            let mut err: *mut c_char = std::ptr::null_mut();
            let h = verse_open(path.as_ptr(), key.as_ptr(), &mut err);
            assert!(!h.is_null());
            let req = CString::new(r#"{"op":"me"}"#).unwrap();
            let r = verse_call(h, req.as_ptr());
            let v: Value = serde_json::from_str(CStr::from_ptr(r).to_str().unwrap()).unwrap();
            assert!(v["ok"]["card"].as_str().unwrap().starts_with("VERSE1:"));
            verse_free(r);
            verse_close(h);

            let bad = CString::new("55".repeat(32)).unwrap();
            let h = verse_open(path.as_ptr(), bad.as_ptr(), &mut err);
            assert!(h.is_null());
            assert!(!err.is_null());
            verse_free(err);
        }
    }
}
