//! The Verse node: the messaging engine that every app and relay runs.
//!
//! It does no I/O itself ("sans-IO"). A transport (the Bluetooth module on a
//! phone, a test harness, later QUIC) tells the node when a link to a
//! neighbour comes up, hands it the bytes that arrive and sends out whatever
//! [`Node::poll_output`] returns. The app calls [`Node::send_text`] and reads
//! [`Node::poll_event`]. That keeps the logic identical on every platform
//! and lets the whole flow be tested without radios.
//!
//! Layers, top to bottom:
//! 1. app message (text or delivery receipt) encrypted with the Double
//!    Ratchet for one contact,
//! 2. a [`Packet`] with a daily-changing recipient tag,
//! 3. a Noise session between the two neighbouring devices,
//! 4. fragments that fit one Bluetooth write.

use std::collections::{HashMap, VecDeque};
use std::path::Path;

use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};
use verse_core::packet::Kind;
use verse_core::ratchet::{Envelope, Ratchet, SignedPrekey};
use verse_core::{
    ContactCard, Fragmenter, Handshake, Identity, Packet, PublicIdentity, Reassembler, Session,
    MAILBOX_PERIOD_MS,
};
use verse_store::{Contact, Message, MessageStatus, Store, StoreError, StoreKey};

/// How long a queued packet is kept and retried.
pub const PACKET_TTL_MS: i64 = 7 * MAILBOX_PERIOD_MS;
/// Recipient tags from this many past days are still accepted.
pub const MAILBOX_WINDOW_DAYS: u64 = 7;
/// Resend unconfirmed packets to a connected contact this often.
pub const RETRY_MS: i64 = 30_000;
/// How long we carry a packet for someone else.
pub const RELAY_TTL_MS: i64 = 24 * 60 * 60 * 1000;
/// Most packets we carry for others at once.
pub const RELAY_CAP: usize = 500;
/// Longest text message, in bytes of UTF-8.
pub const MAX_TEXT: usize = 8 * 1024;
/// Longest call signal (an SDP offer with many codecs is a few KB).
pub const MAX_SIGNAL: usize = 32 * 1024;

const FRAME_HANDSHAKE: u8 = 1;
const FRAME_DATA: u8 = 2;

pub type LinkId = u64;

#[derive(Debug, thiserror::Error)]
pub enum NodeError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Core(#[from] verse_core::Error),
    #[error("unknown contact")]
    UnknownContact,
    #[error("this is your own card")]
    OwnCard,
    #[error("message is too long")]
    TooLong,
}

pub type Result<T> = std::result::Result<T, NodeError>;

/// Something the app should show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// A neighbour finished the secure handshake.
    PeerConnected {
        link: LinkId,
        peer: PublicIdentity,
        is_contact: bool,
    },
    PeerDisconnected {
        link: LinkId,
        peer: Option<PublicIdentity>,
    },
    MessageReceived(Message),
    MessageStatus {
        id: i64,
        status: MessageStatus,
    },
    /// A live call signal from a contact (offer, answer, ICE candidate,
    /// hang-up...). Not stored: it only matters while the call is on.
    Signal {
        peer: PublicIdentity,
        data: String,
    },
}

/// Bytes the transport must write to a link, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Output {
    pub link: LinkId,
    pub data: Vec<u8>,
}

/// What travels inside the Double Ratchet.
#[derive(Serialize, Deserialize)]
enum Inner {
    Text {
        text: String,
        sent_at: i64,
    },
    Receipt {
        packet_id: [u8; 16],
    },
    /// Call signalling. New variants go at the end: postcard numbers them.
    Signal {
        data: String,
    },
}

enum LinkState {
    Handshaking(Box<Handshake>),
    Open {
        session: Box<Session>,
        peer: PublicIdentity,
    },
    Failed,
}

struct Link {
    mtu: usize,
    fragmenter: Fragmenter,
    reassembler: Reassembler,
    state: LinkState,
}

fn day_of(now: i64) -> u64 {
    (now.max(0) / MAILBOX_PERIOD_MS) as u64
}

pub struct Node {
    store: Store,
    me: Identity,
    links: HashMap<LinkId, Link>,
    last_sent: HashMap<[u8; 16], i64>,
    outputs: VecDeque<Output>,
    events: VecDeque<Event>,
}

impl Node {
    /// Open (or create) the node's encrypted database.
    pub fn open(path: impl AsRef<Path>, key: &StoreKey, now: i64) -> Result<Self> {
        Self::with_store(Store::open(path, key)?, now)
    }

    pub fn open_in_memory(key: &StoreKey, now: i64) -> Result<Self> {
        Self::with_store(Store::open_in_memory(key)?, now)
    }

    fn with_store(store: Store, now: i64) -> Result<Self> {
        let me = store.identity()?;
        if store.current_prekey()?.is_none() {
            let id = OsRng.next_u32();
            store.save_prekey(&SignedPrekey::generate(id), now)?;
        }
        Ok(Node {
            store,
            me,
            links: HashMap::new(),
            last_sent: HashMap::new(),
            outputs: VecDeque::new(),
            events: VecDeque::new(),
        })
    }

    pub fn identity(&self) -> PublicIdentity {
        self.me.public()
    }

    /// Peers with an open, authenticated link right now.
    pub fn connected_peers(&self) -> Vec<PublicIdentity> {
        self.open_peers()
    }

    /// Ids of all links the node knows.
    pub fn link_ids(&self) -> Vec<LinkId> {
        self.links.keys().copied().collect()
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    pub fn set_name(&self, name: &str) -> Result<()> {
        // Validate through the card rules before saving.
        let prekey = self.store.current_prekey()?.expect("created on open");
        ContactCard::new(&self.me, name, &prekey)?;
        self.store.set_profile_name(name.trim())?;
        Ok(())
    }

    /// Our contact card as text, for a QR code or an invite link.
    pub fn my_card(&self) -> Result<String> {
        let prekey = self.store.current_prekey()?.expect("created on open");
        let name = self.store.profile_name()?.unwrap_or_else(|| "Verse".into());
        Ok(ContactCard::new(&self.me, &name, &prekey)?.to_text()?)
    }

    /// Add (or update) a contact from a scanned card.
    pub fn add_contact(&mut self, card_text: &str, now: i64) -> Result<Contact> {
        let card = ContactCard::from_text(card_text)?;
        if *card.identity() == self.me.public() {
            return Err(NodeError::OwnCard);
        }
        let added_at = self
            .store
            .contact(card.identity())?
            .map_or(now, |c| c.added_at);
        let contact = Contact {
            identity: *card.identity(),
            name: card.name.clone(),
            bundle: Some(card.bundle),
            added_at,
        };
        self.store.add_contact(&contact)?;
        // If they are already connected, deliver anything waiting for them.
        self.flush_to(&contact.identity, now)?;
        Ok(contact)
    }

    // ---- app side -------------------------------------------------------

    /// Write a message. It is stored right away and sent as soon as there is
    /// a route; [`Event::MessageStatus`] reports progress.
    pub fn send_text(&mut self, to: &PublicIdentity, text: &str, now: i64) -> Result<i64> {
        if text.len() > MAX_TEXT {
            return Err(NodeError::TooLong);
        }
        if self.store.contact(to)?.is_none() {
            return Err(NodeError::UnknownContact);
        }
        let packet = self.seal(
            to,
            &Inner::Text {
                text: text.to_string(),
                sent_at: now,
            },
            now,
        )?;
        let id = self.store.add_message(
            to,
            true,
            text.as_bytes(),
            now,
            MessageStatus::Queued,
            Some(&packet.id),
        )?;
        self.store.queue_packet(&packet, now + PACKET_TTL_MS)?;
        if self.open_peers().contains(to) {
            self.flush_to(to, now)?;
        } else if self.spread(&packet, None)? {
            // No direct route: neighbours carry it on through the mesh.
            self.mark_sent(&packet.id)?;
        }
        Ok(id)
    }

    /// Send a live call signal to a contact right now. Unlike text it is not
    /// stored or retried: a late signal is useless. Returns whether it left
    /// this device (directly or to neighbours that pass it on).
    pub fn send_signal(&mut self, to: &PublicIdentity, data: &str, now: i64) -> Result<bool> {
        if data.len() > MAX_SIGNAL {
            return Err(NodeError::TooLong);
        }
        if self.store.contact(to)?.is_none() {
            return Err(NodeError::UnknownContact);
        }
        let packet = self.seal(
            to,
            &Inner::Signal {
                data: data.to_string(),
            },
            now,
        )?;
        if self.send_packet_to(to, &packet)? {
            return Ok(true);
        }
        self.spread(&packet, None)
    }

    pub fn poll_output(&mut self) -> Option<Output> {
        self.outputs.pop_front()
    }

    pub fn poll_event(&mut self) -> Option<Event> {
        self.events.pop_front()
    }

    /// Housekeeping; call every few seconds.
    pub fn tick(&mut self, now: i64) -> Result<()> {
        let peers: Vec<PublicIdentity> = self.open_peers();
        for p in peers {
            self.flush_to(&p, now)?;
        }
        self.store.prune(now - PACKET_TTL_MS, now)?;
        self.last_sent.retain(|_, t| now - *t < PACKET_TTL_MS);
        Ok(())
    }

    // ---- transport side -------------------------------------------------

    /// A new link to a neighbour. The side that opened the connection
    /// (Bluetooth central) is the `initiator`. `mtu` is the largest write.
    pub fn link_up(&mut self, link: LinkId, mtu: usize, initiator: bool) -> Result<()> {
        let mut hs = if initiator {
            Handshake::initiator(&self.me, None)?
        } else {
            Handshake::responder(&self.me)?
        };
        let first = if initiator { Some(hs.write()?) } else { None };
        self.links.insert(
            link,
            Link {
                mtu,
                fragmenter: Fragmenter::new(),
                reassembler: Reassembler::new(),
                state: LinkState::Handshaking(Box::new(hs)),
            },
        );
        if let Some(m) = first {
            self.send_frame(link, FRAME_HANDSHAKE, &m)?;
        }
        Ok(())
    }

    /// The link's maximum write size changed (MTU negotiation finished).
    pub fn link_mtu(&mut self, link: LinkId, mtu: usize) {
        if let Some(l) = self.links.get_mut(&link) {
            l.mtu = mtu;
        }
    }

    pub fn link_down(&mut self, link: LinkId) {
        if let Some(l) = self.links.remove(&link) {
            let peer = match l.state {
                LinkState::Open { peer, .. } => Some(peer),
                _ => None,
            };
            self.events
                .push_back(Event::PeerDisconnected { link, peer });
        }
    }

    /// Bytes that arrived on a link. A protocol error closes only that
    /// link's state (the transport should then disconnect it); it is
    /// returned so the caller can log it.
    pub fn link_data(&mut self, link: LinkId, data: &[u8], now: i64) -> Result<()> {
        let Some(l) = self.links.get_mut(&link) else {
            return Ok(());
        };
        let Some(frame) = l.reassembler.push(data, now)? else {
            return Ok(());
        };
        let res = self.on_frame(link, &frame, now);
        if res.is_err() {
            if let Some(l) = self.links.get_mut(&link) {
                if matches!(l.state, LinkState::Handshaking(_)) {
                    l.state = LinkState::Failed;
                }
            }
        }
        res
    }

    fn on_frame(&mut self, link: LinkId, frame: &[u8], now: i64) -> Result<()> {
        let (&kind, body) = frame.split_first().ok_or(verse_core::Error::Malformed)?;
        let l = self.links.get_mut(&link).expect("checked by caller");
        match (&mut l.state, kind) {
            (LinkState::Handshaking(hs), FRAME_HANDSHAKE) => {
                hs.read(body)?;
                let reply = if !hs.is_finished() && hs.is_my_turn() {
                    Some(hs.write()?)
                } else {
                    None
                };
                let finished = hs.is_finished();
                if let Some(r) = reply {
                    self.send_frame(link, FRAME_HANDSHAKE, &r)?;
                }
                if finished {
                    self.finish_handshake(link, now)?;
                }
                Ok(())
            }
            (LinkState::Open { session, .. }, FRAME_DATA) => {
                let plain = session.decrypt(body)?;
                let packet = Packet::decode(&plain)?;
                self.on_packet(packet, link, now)
            }
            _ => Err(verse_core::Error::Malformed.into()),
        }
    }

    fn finish_handshake(&mut self, link: LinkId, now: i64) -> Result<()> {
        let l = self.links.get_mut(&link).expect("present");
        let LinkState::Handshaking(hs) = std::mem::replace(&mut l.state, LinkState::Failed) else {
            return Ok(());
        };
        let session = hs.into_session()?;
        let peer = *session.peer();
        l.state = LinkState::Open {
            session: Box::new(session),
            peer,
        };
        let is_contact = self.store.contact(&peer)?.is_some();
        self.events.push_back(Event::PeerConnected {
            link,
            peer,
            is_contact,
        });
        // A fresh link: resend everything waiting for this peer right away,
        // then hand over what we carry for others (store-carry-forward).
        self.flush_now(&peer, now)?;
        self.hand_over(link, &peer, now)
    }

    /// Give a new neighbour our own undelivered packets for other people and
    /// the packets we carry, so they can travel on through the mesh.
    fn hand_over(&mut self, link: LinkId, peer: &PublicIdentity, now: i64) -> Result<()> {
        let theirs = mailboxes(peer, now);
        let mut packets = self.store.queued_packets(None, now)?;
        packets.retain(|p| p.recipient.is_some_and(|r| !theirs.contains(&r)));
        packets.extend(self.store.relay_packets(now)?);
        for p in packets {
            self.send_on_link(link, &p)?;
            self.mark_sent(&p.id)?;
        }
        Ok(())
    }

    // ---- packets --------------------------------------------------------

    fn my_mailboxes(&self, now: i64) -> Vec<[u8; 16]> {
        mailboxes(&self.me.public(), now)
    }

    fn on_packet(&mut self, mut packet: Packet, from: LinkId, now: i64) -> Result<()> {
        if packet.kind != Kind::Message {
            return Ok(());
        }
        let Some(rcpt) = packet.recipient else {
            return Ok(());
        };
        if !self.my_mailboxes(now).contains(&rcpt) {
            // Not for us: pass it on through the mesh, once.
            if !self.store.mark_seen(&packet.id, now)? || packet.ttl <= 1 {
                return Ok(());
            }
            packet.ttl -= 1;
            self.store
                .queue_relay(&packet, now + RELAY_TTL_MS, RELAY_CAP)?;
            self.spread(&packet, Some(from))?;
            return Ok(());
        }
        if !self.store.mark_seen(&packet.id, now)? {
            // A repeat: our receipt was probably lost. Send it again.
            if let Some(m) = self.store.message_by_packet(&packet.id)? {
                if !m.outgoing {
                    self.send_receipt(&m.peer, packet.id, now)?;
                }
            }
            return Ok(());
        }
        let env = Envelope::decode(&packet.body)?;
        let Some((ratchet, plain)) = self.open_envelope(&env)? else {
            return Ok(());
        };
        let peer = *ratchet.peer();
        self.store.save_session(&ratchet, now)?;
        let Ok(inner) = postcard::from_bytes::<Inner>(&plain) else {
            // A kind of message from a newer version: skip it, keep the link.
            return Ok(());
        };
        match inner {
            Inner::Text { text, .. } => {
                let id = self.store.add_message(
                    &peer,
                    false,
                    text.as_bytes(),
                    now,
                    MessageStatus::Received,
                    Some(&packet.id),
                )?;
                let msg = self
                    .store
                    .message_by_packet(&packet.id)?
                    .filter(|m| m.id == id)
                    .expect("just stored");
                self.events.push_back(Event::MessageReceived(msg));
                self.send_receipt(&peer, packet.id, now)?;
            }
            Inner::Receipt { packet_id } => {
                if let Some(m) = self.store.message_by_packet(&packet_id)? {
                    if m.outgoing && m.peer == peer && m.status != MessageStatus::Delivered {
                        self.store
                            .set_message_status(m.id, MessageStatus::Delivered)?;
                        self.events.push_back(Event::MessageStatus {
                            id: m.id,
                            status: MessageStatus::Delivered,
                        });
                    }
                }
                self.store.remove_packet(&packet_id)?;
                self.last_sent.remove(&packet_id);
            }
            Inner::Signal { data } => {
                self.events.push_back(Event::Signal { peer, data });
            }
        }
        Ok(())
    }

    /// Find the session an envelope belongs to and decrypt it. Headers do
    /// not name the sender, so we try the sessions we have, then a new one
    /// if the envelope starts a session. Only contacts are accepted.
    fn open_envelope(&self, env: &Envelope) -> Result<Option<(Ratchet, Vec<u8>)>> {
        if let Some(init) = env.init {
            if let Some(mut r) = self.store.session(&init.sender)? {
                if let Ok(p) = r.decrypt(env) {
                    return Ok(Some((r, p)));
                }
            }
            if self.store.contact(&init.sender)?.is_none() {
                return Ok(None);
            }
            let Some(prekey) = self.store.prekey(init.prekey_id)? else {
                return Ok(None);
            };
            return Ok(Ratchet::accept(&self.me, &prekey, env).ok());
        }
        for mut r in self.store.sessions()? {
            if let Ok(p) = r.decrypt(env) {
                if self.store.contact(r.peer())?.is_none() {
                    return Ok(None);
                }
                return Ok(Some((r, p)));
            }
        }
        Ok(None)
    }

    /// Encrypt `inner` for `to` and wrap it in a packet. Saves the session.
    fn seal(&mut self, to: &PublicIdentity, inner: &Inner, now: i64) -> Result<Packet> {
        let mut ratchet = match self.store.session(to)? {
            Some(r) => r,
            None => {
                let contact = self.store.contact(to)?.ok_or(NodeError::UnknownContact)?;
                let bundle = contact.bundle.ok_or(NodeError::UnknownContact)?;
                Ratchet::initiate(&self.me, &bundle)?
            }
        };
        let plain = postcard::to_allocvec(inner).map_err(|_| verse_core::Error::Malformed)?;
        let env = ratchet.encrypt(&plain)?;
        self.store.save_session(&ratchet, now)?;
        let packet = Packet::new(Kind::Message, Some(to.mailbox(day_of(now))), env.encode()?);
        self.store.mark_seen(&packet.id, now)?;
        Ok(packet)
    }

    fn send_receipt(&mut self, to: &PublicIdentity, packet_id: [u8; 16], now: i64) -> Result<()> {
        let p = self.seal(to, &Inner::Receipt { packet_id }, now)?;
        // Receipts are not retried on their own: a lost one is answered by
        // the sender repeating the message, and we answer the repeat.
        if !self.send_packet_to(to, &p)? {
            self.store.queue_packet(&p, now + PACKET_TTL_MS)?;
            self.spread(&p, None)?;
        }
        Ok(())
    }

    fn open_peers(&self) -> Vec<PublicIdentity> {
        let mut v: Vec<PublicIdentity> = self
            .links
            .values()
            .filter_map(|l| match &l.state {
                LinkState::Open { peer, .. } => Some(*peer),
                _ => None,
            })
            .collect();
        v.sort_by_key(|p| p.fingerprint());
        v.dedup();
        v
    }

    /// Send queued packets for `peer` that were not sent recently.
    fn flush_to(&mut self, peer: &PublicIdentity, now: i64) -> Result<()> {
        self.flush(peer, now, false)
    }

    /// Send all queued packets for `peer`, ignoring the retry timer.
    fn flush_now(&mut self, peer: &PublicIdentity, now: i64) -> Result<()> {
        self.flush(peer, now, true)
    }

    fn flush(&mut self, peer: &PublicIdentity, now: i64, force: bool) -> Result<()> {
        if !self.open_peers().contains(peer) {
            return Ok(());
        }
        for tag in mailboxes(peer, now) {
            for p in self.store.queued_packets(Some(&tag), now)? {
                let recent = self
                    .last_sent
                    .get(&p.id)
                    .is_some_and(|t| now - *t < RETRY_MS);
                if recent && !force {
                    continue;
                }
                if self.send_packet_to(peer, &p)? {
                    self.last_sent.insert(p.id, now);
                    self.mark_sent(&p.id)?;
                }
            }
        }
        Ok(())
    }

    /// Send a packet to every open link except `except`. Returns whether it
    /// went anywhere.
    fn spread(&mut self, packet: &Packet, except: Option<LinkId>) -> Result<bool> {
        let links: Vec<LinkId> = self
            .links
            .iter()
            .filter(|(id, l)| Some(**id) != except && matches!(l.state, LinkState::Open { .. }))
            .map(|(id, _)| *id)
            .collect();
        for &link in &links {
            self.send_on_link(link, packet)?;
        }
        Ok(!links.is_empty())
    }

    /// Our queued message left this device: show it as sent.
    fn mark_sent(&mut self, packet_id: &[u8; 16]) -> Result<()> {
        if let Some(m) = self.store.message_by_packet(packet_id)? {
            if m.outgoing && m.status == MessageStatus::Queued {
                self.store.set_message_status(m.id, MessageStatus::Sent)?;
                self.events.push_back(Event::MessageStatus {
                    id: m.id,
                    status: MessageStatus::Sent,
                });
            }
        }
        Ok(())
    }

    /// Send a packet over a link to `peer`, if one is open.
    fn send_packet_to(&mut self, peer: &PublicIdentity, packet: &Packet) -> Result<bool> {
        let link = self.links.iter().find_map(|(id, l)| match &l.state {
            LinkState::Open { peer: p, .. } if p == peer => Some(*id),
            _ => None,
        });
        let Some(link) = link else {
            return Ok(false);
        };
        self.send_on_link(link, packet)?;
        Ok(true)
    }

    fn send_on_link(&mut self, link: LinkId, packet: &Packet) -> Result<()> {
        let bytes = packet.encode()?;
        let Some(Link {
            state: LinkState::Open { session, .. },
            ..
        }) = self.links.get_mut(&link)
        else {
            return Ok(());
        };
        let ct = session.encrypt(&bytes)?;
        self.send_frame(link, FRAME_DATA, &ct)
    }

    fn send_frame(&mut self, link: LinkId, kind: u8, body: &[u8]) -> Result<()> {
        let l = self.links.get_mut(&link).expect("caller checked");
        let mut frame = Vec::with_capacity(body.len() + 1);
        frame.push(kind);
        frame.extend_from_slice(body);
        for data in l.fragmenter.split(&frame, l.mtu)? {
            self.outputs.push_back(Output { link, data });
        }
        Ok(())
    }
}

/// Recipient tags of `who` that are still valid at `now`.
fn mailboxes(who: &PublicIdentity, now: i64) -> Vec<[u8; 16]> {
    let today = day_of(now);
    (0..=MAILBOX_WINDOW_DAYS)
        .filter_map(|back| today.checked_sub(back))
        .chain(std::iter::once(today + 1))
        .map(|d| who.mailbox(d))
        .collect()
}

#[cfg(test)]
mod tests;
