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
use std::path::{Path, PathBuf};

use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};
use verse_core::contact::clean_name;
use verse_core::packet::Kind;
use verse_core::ratchet::{Envelope, PrekeyBundle, Ratchet, SignedPrekey};
use verse_core::{
    ContactCard, Fragmenter, Handshake, Identity, Packet, PublicIdentity, Reassembler, Seed,
    Session, SignedPost, CHANNEL_KEY, MAILBOX_PERIOD_MS,
};
pub use verse_store::FileState;
use verse_store::{
    ChannelPost, Contact, ContactState, Group, Message, MessageStatus, Profile, Store, StoreError,
    StoreKey,
};

mod files;
pub use files::{
    safe_file_name, FileTarget, OutgoingFile, FILE_CHUNK, FILE_WINDOW, MAX_FILE, MAX_THUMB,
};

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
/// Longest "about me", in bytes of UTF-8.
pub const MAX_ABOUT: usize = 512;
/// Largest profile picture, in bytes (a small JPEG made by the app).
pub const MAX_AVATAR: usize = 10 * 1024;
/// Most people in one group, us included.
pub const MAX_GROUP: usize = 50;
/// Most channel posts handed to a neighbour that is behind.
pub const CHANNEL_CATCH_UP: u32 = 20;
/// Name shown for someone who wrote to us before their profile arrived.
pub const UNKNOWN_NAME: &str = "Новый контакт";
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
    #[error("that phone is not connected")]
    NotConnected,
    #[error("this is your own card")]
    OwnCard,
    #[error("message is too long")]
    TooLong,
    #[error("invalid profile")]
    BadProfile,
    #[error("unknown group")]
    UnknownGroup,
    #[error("only the group's creator can do that")]
    NotGroupOwner,
    #[error("a group holds at most {MAX_GROUP} people")]
    GroupTooBig,
    #[error("this is not the key of the update channel")]
    WrongChannelKey,
    #[error("only the creator can post to the update channel")]
    NotChannelOwner,
    #[error("cannot read or write the file")]
    File,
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
    /// A contact appeared (someone wrote to us) or changed their profile.
    ContactUpdated(PublicIdentity),
    /// A group was created, changed or removed.
    GroupUpdated([u8; 16]),
    /// A new post in the update channel.
    ChannelPost(ChannelPost),
    /// A live call signal from a contact (offer, answer, ICE candidate,
    /// hang-up...). Not stored: it only matters while the call is on.
    Signal {
        peer: PublicIdentity,
        data: String,
    },
    /// A file moved on: `done` of `total` pieces sent (confirmed) or
    /// received.
    FileProgress {
        message: i64,
        done: u32,
        total: u32,
        state: FileState,
    },
    /// A phone held right next to ours showed us its contact card
    /// (`accept` = they already said yes to the exchange). The card is
    /// checked: it belongs to the peer on the other end of `link`.
    Touch {
        link: LinkId,
        peer: PublicIdentity,
        name: String,
        about: String,
        avatar: Option<Vec<u8>>,
        accept: bool,
        is_contact: bool,
    },
}

/// Bytes the transport must write to a link, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Output {
    pub link: LinkId,
    pub data: Vec<u8>,
}

/// What travels inside the Double Ratchet. New variants go at the end only,
/// so older apps can still read the ones they know.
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
    /// The sender's profile, plus a prekey so we can add them to groups.
    Profile {
        version: i64,
        name: String,
        about: String,
        avatar: Vec<u8>,
        bundle: PrekeyBundle,
    },
    /// The full state of a group, sent by its owner to every member.
    GroupInvite {
        id: [u8; 16],
        name: String,
        /// Everyone except the owner (who is the sender): name and prekey.
        members: Vec<(String, PrekeyBundle)>,
    },
    GroupText {
        id: [u8; 16],
        text: String,
        sent_at: i64,
    },
    GroupLeave {
        id: [u8; 16],
    },
    /// A file (to a contact, or to a group if `group` is set); its pieces
    /// follow once we confirm this.
    FileOffer {
        id: [u8; 16],
        group: Option<[u8; 16]>,
        name: String,
        mime: String,
        size: u64,
        hash: [u8; 32],
        thumb: Vec<u8>,
        sent_at: i64,
    },
    FileChunk {
        id: [u8; 16],
        index: u32,
        data: Vec<u8>,
    },
}

/// Body of an `Announce` packet sent to each new neighbour.
#[derive(Serialize, Deserialize)]
struct Hello {
    /// Newest update-channel post we have.
    channel_head: u64,
}

/// `Announce` bodies that start with this carry a [`Touch`], not a
/// [`Hello`]. Ten 0xFF bytes are a varint that never ends, so apps from
/// before touch exchange fail to read a `Hello` from it and ignore it.
const TOUCH_MAGIC: [u8; 11] = [
    0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, b'T',
];

/// Our contact card for a phone held right next to ours. Only ever sent on
/// one link (never relayed), inside that link's Noise session.
#[derive(Clone, Serialize, Deserialize)]
struct Touch {
    card: String,
    about: String,
    avatar: Vec<u8>,
    /// We already agreed to exchange contacts.
    accept: bool,
}

/// How many recent touch cards the node remembers (for `touch_accept`).
const TOUCH_KEEP: usize = 16;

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
    channel_key: [u8; 32],
    links: HashMap<LinkId, Link>,
    last_sent: HashMap<[u8; 16], i64>,
    outputs: VecDeque<Output>,
    events: VecDeque<Event>,
    files_dir: Option<PathBuf>,
    /// Touch cards received lately, newest last.
    touches: Vec<(PublicIdentity, Touch)>,
}

impl Node {
    /// Open (or create) the node's encrypted database.
    pub fn open(path: impl AsRef<Path>, key: &StoreKey, now: i64) -> Result<Self> {
        let path = path.as_ref();
        let mut node = Self::with_store(Store::open(path, key)?, now)?;
        let dir = path.parent().unwrap_or(Path::new("."));
        node.files_dir = Some(dir.join("verse-files"));
        Ok(node)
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
            channel_key: CHANNEL_KEY,
            links: HashMap::new(),
            last_sent: HashMap::new(),
            outputs: VecDeque::new(),
            events: VecDeque::new(),
            files_dir: None,
            touches: Vec::new(),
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

    /// Use another update channel (tests, private builds).
    pub fn set_channel_key(&mut self, key: [u8; 32]) {
        self.channel_key = key;
    }

    pub fn set_name(&mut self, name: &str, now: i64) -> Result<()> {
        let p = self.store.profile()?;
        self.set_profile(name, &p.about, p.avatar, now)
    }

    pub fn profile(&self) -> Result<Profile> {
        Ok(self.store.profile()?)
    }

    /// Change our name, "about me" and picture. Contacts we talk to get the
    /// new profile right away; others with their first message from us.
    pub fn set_profile(
        &mut self,
        name: &str,
        about: &str,
        avatar: Option<Vec<u8>>,
        now: i64,
    ) -> Result<()> {
        let name = clean_name(name).map_err(|_| NodeError::BadProfile)?;
        let about = about.trim();
        if about.len() > MAX_ABOUT || avatar.as_ref().is_some_and(|a| a.len() > MAX_AVATAR) {
            return Err(NodeError::BadProfile);
        }
        let old = self.store.profile()?;
        if old.name == name && old.about == about && old.avatar == avatar {
            return Ok(());
        }
        self.store.set_profile(&Profile {
            name,
            about: about.to_string(),
            avatar,
            version: 0,
        })?;
        for c in self.store.contacts()? {
            if self.store.session(&c.identity)?.is_some() {
                self.send_profile_if_needed(&c.identity, now)?;
            }
        }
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
        let old = self.store.contact(card.identity())?;
        let contact = match old {
            // Keep the richer profile they sent us; just accept them.
            Some(c) => Contact {
                bundle: Some(card.bundle),
                name: if c.profile_ver > 0 {
                    c.name
                } else {
                    card.name.clone()
                },
                state: ContactState::Contact,
                ..c
            },
            None => Contact {
                identity: *card.identity(),
                name: card.name.clone(),
                bundle: Some(card.bundle),
                added_at: now,
                ..Default::default()
            },
        };
        self.store.add_contact(&contact)?;
        // If they are already connected, deliver anything waiting for them.
        self.flush_to(&contact.identity, now)?;
        Ok(contact)
    }

    /// Accept someone who wrote to us first.
    pub fn accept_contact(&mut self, who: &PublicIdentity) -> Result<()> {
        if self.store.contact(who)?.is_none() {
            return Err(NodeError::UnknownContact);
        }
        self.store.set_contact_state(who, ContactState::Contact)?;
        Ok(())
    }

    fn send_profile_if_needed(&mut self, to: &PublicIdentity, now: i64) -> Result<()> {
        let p = self.store.profile()?;
        if p.version == 0 || self.store.profile_sent(to)? >= p.version {
            return Ok(());
        }
        let prekey = self.store.current_prekey()?.expect("created on open");
        let inner = Inner::Profile {
            version: p.version,
            name: p.name,
            about: p.about,
            avatar: p.avatar.unwrap_or_default(),
            bundle: prekey.bundle(&self.me),
        };
        let packet = self.seal(to, &inner, now)?;
        self.dispatch(to, &packet, now)?;
        self.store.set_profile_sent(to, p.version)?;
        Ok(())
    }

    // ---- groups ---------------------------------------------------------

    /// Start a group with some of our contacts.
    pub fn create_group(
        &mut self,
        name: &str,
        members: &[PublicIdentity],
        now: i64,
    ) -> Result<Group> {
        let name = clean_name(name).map_err(|_| NodeError::BadProfile)?;
        let mut id = [0u8; 16];
        OsRng.fill_bytes(&mut id);
        let me = self.me.public();
        let mut all = vec![me];
        for m in members {
            if !all.contains(m) {
                all.push(*m);
            }
        }
        let group = Group {
            id,
            name,
            owner: me,
            members: all,
            created_at: now,
            updated_at: now,
        };
        self.check_members(&group)?;
        self.store.save_group(&group)?;
        self.send_invites(&group, now)?;
        Ok(group)
    }

    /// Add people to a group we created.
    pub fn add_group_members(
        &mut self,
        id: &[u8; 16],
        members: &[PublicIdentity],
        now: i64,
    ) -> Result<Group> {
        let mut group = self.store.group(id)?.ok_or(NodeError::UnknownGroup)?;
        if group.owner != self.me.public() {
            return Err(NodeError::NotGroupOwner);
        }
        for m in members {
            if !group.members.contains(m) {
                group.members.push(*m);
            }
        }
        group.updated_at = now;
        self.check_members(&group)?;
        self.store.save_group(&group)?;
        self.send_invites(&group, now)?;
        Ok(group)
    }

    /// Leave a group: the others stop sending to us, and it is deleted here.
    pub fn leave_group(&mut self, id: &[u8; 16], now: i64) -> Result<()> {
        let group = self.store.group(id)?.ok_or(NodeError::UnknownGroup)?;
        let me = self.me.public();
        for m in group.members.iter().filter(|m| **m != me) {
            match self.seal(m, &Inner::GroupLeave { id: *id }, now) {
                Ok(p) => self.dispatch(m, &p, now)?,
                Err(NodeError::UnknownContact) => {}
                Err(e) => return Err(e),
            }
        }
        self.store.remove_group(id)?;
        self.clean_files()
    }

    /// Write to a group. Every member gets their own encrypted copy.
    pub fn send_group_text(&mut self, id: &[u8; 16], text: &str, now: i64) -> Result<i64> {
        if text.len() > MAX_TEXT {
            return Err(NodeError::TooLong);
        }
        let group = self.store.group(id)?.ok_or(NodeError::UnknownGroup)?;
        let me = self.me.public();
        let msg = self.store.add_group_message(
            id,
            &me,
            true,
            text.as_bytes(),
            now,
            MessageStatus::Queued,
            None,
        )?;
        let inner = Inner::GroupText {
            id: *id,
            text: text.to_string(),
            sent_at: now,
        };
        for m in group.members.iter().filter(|m| **m != me) {
            self.send_profile_if_needed(m, now).or_else(skip_unknown)?;
            let packet = match self.seal(m, &inner, now) {
                Ok(p) => p,
                Err(NodeError::UnknownContact) => continue,
                Err(e) => return Err(e),
            };
            self.store.link_packet(&packet.id, msg)?;
            self.dispatch(m, &packet, now)?;
        }
        Ok(msg)
    }

    fn check_members(&self, group: &Group) -> Result<()> {
        if group.members.len() > MAX_GROUP {
            return Err(NodeError::GroupTooBig);
        }
        let me = self.me.public();
        for m in group.members.iter().filter(|m| **m != me) {
            if self.member_bundle(m)?.is_none() {
                return Err(NodeError::UnknownContact);
            }
        }
        Ok(())
    }

    /// A prekey of `who` we can pass on to other group members.
    fn member_bundle(&self, who: &PublicIdentity) -> Result<Option<(String, PrekeyBundle)>> {
        Ok(self
            .store
            .contact(who)?
            .and_then(|c| c.bundle.map(|b| (c.name, b))))
    }

    fn send_invites(&mut self, group: &Group, now: i64) -> Result<()> {
        let me = self.me.public();
        let mut members = Vec::new();
        for m in group.members.iter().filter(|m| **m != me) {
            members.extend(self.member_bundle(m)?);
        }
        let inner = Inner::GroupInvite {
            id: group.id,
            name: group.name.clone(),
            members,
        };
        for m in group.members.iter().filter(|m| **m != me) {
            self.send_profile_if_needed(m, now).or_else(skip_unknown)?;
            match self.seal(m, &inner, now) {
                Ok(p) => self.dispatch(m, &p, now)?,
                Err(NodeError::UnknownContact) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    // ---- update channel -------------------------------------------------

    /// Whether this device holds the update channel's secret key.
    pub fn is_channel_owner(&self) -> Result<bool> {
        Ok(self.channel_public()? == Some(self.channel_key))
    }

    /// Public half of the channel key stored on this device, if any.
    pub fn channel_public(&self) -> Result<Option<[u8; 32]>> {
        Ok(self
            .store
            .channel_seed()?
            .map(|s| Identity::from_seed(s).public().sign))
    }

    /// Make a new channel key on this device (the secret never leaves it)
    /// and return its public half, to be built into the app as the
    /// channel's key. Until then this device cannot post.
    pub fn create_channel_key(&mut self) -> Result<[u8; 32]> {
        if let Some(existing) = self.channel_public()? {
            return Ok(existing);
        }
        let id = Identity::generate();
        self.store.set_channel_seed(Some(id.seed()))?;
        Ok(id.public().sign)
    }

    /// Install the channel's secret key on the creator's device.
    pub fn import_channel_key(&mut self, seed: [u8; 32]) -> Result<()> {
        let seed = Seed::from_bytes(seed);
        if Identity::from_seed(seed.clone()).public().sign != self.channel_key {
            return Err(NodeError::WrongChannelKey);
        }
        self.store.set_channel_seed(Some(&seed))?;
        Ok(())
    }

    /// Publish a post. It spreads to everyone through the mesh.
    pub fn post_to_channel(&mut self, text: &str, now: i64) -> Result<ChannelPost> {
        if !self.is_channel_owner()? {
            return Err(NodeError::NotChannelOwner);
        }
        let seed = self.store.channel_seed()?.expect("checked above");
        let owner = Identity::from_seed(seed);
        let seq = self.store.channel_head()? + 1;
        let signed = SignedPost::new(&owner, seq, now, text.trim())?;
        let packet = Packet::new(Kind::Channel, None, signed.encode()?);
        let post = ChannelPost {
            seq,
            at: now,
            text: signed.text.clone(),
        };
        self.store.add_channel_post(&post, &packet)?;
        self.store.mark_seen(&packet.id, now)?;
        self.spread(&packet, None)?;
        self.events.push_back(Event::ChannelPost(post.clone()));
        Ok(post)
    }

    fn on_channel_packet(&mut self, packet: Packet, from: LinkId, now: i64) -> Result<()> {
        if !self.store.mark_seen(&packet.id, now)? {
            return Ok(());
        }
        let Ok(signed) = SignedPost::decode(&packet.body) else {
            return Ok(());
        };
        if signed.verify(&self.channel_key).is_err() {
            return Ok(());
        }
        let post = ChannelPost {
            seq: signed.seq,
            at: signed.at,
            text: signed.text,
        };
        if self.store.add_channel_post(&post, &packet)? {
            self.events.push_back(Event::ChannelPost(post));
            self.spread(&packet, Some(from))?;
        }
        Ok(())
    }

    // ---- app side -------------------------------------------------------

    /// Write a message. It is stored right away and sent as soon as there is
    /// a route; [`Event::MessageStatus`] reports progress.
    pub fn send_text(&mut self, to: &PublicIdentity, text: &str, now: i64) -> Result<i64> {
        if text.len() > MAX_TEXT {
            return Err(NodeError::TooLong);
        }
        let contact = self.store.contact(to)?.ok_or(NodeError::UnknownContact)?;
        if contact.state != ContactState::Contact {
            // Answering someone who wrote first accepts them.
            self.store.set_contact_state(to, ContactState::Contact)?;
        }
        self.send_profile_if_needed(to, now)?;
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
        self.dispatch(to, &packet, now)?;
        Ok(id)
    }

    /// Queue a packet for `to` and send it on the best route we have now.
    fn dispatch(&mut self, to: &PublicIdentity, packet: &Packet, now: i64) -> Result<()> {
        self.store.queue_packet(packet, now + PACKET_TTL_MS)?;
        if self.open_peers().contains(to) {
            self.flush_to(to, now)?;
        } else if self.spread(packet, None)? {
            // No direct route: neighbours carry it on through the mesh.
            self.mark_sent(&packet.id)?;
        }
        Ok(())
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
        self.hand_over(link, &peer, now)?;
        let hello = Hello {
            channel_head: self.store.channel_head()?,
        };
        let body = postcard::to_allocvec(&hello).map_err(|_| verse_core::Error::Malformed)?;
        self.send_on_link(link, &Packet::new(Kind::Announce, None, body))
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
        match packet.kind {
            Kind::Message => {}
            Kind::Channel => return self.on_channel_packet(packet, from, now),
            Kind::Announce if packet.body.starts_with(&TOUCH_MAGIC) => {
                return self.on_touch(&packet.body[TOUCH_MAGIC.len()..], from)
            }
            Kind::Announce => return self.on_hello(&packet, from),
            Kind::Ack => return Ok(()),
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
            if let Some(peer) = self.store.seen_peer(&packet.id)? {
                self.send_receipt(&peer, packet.id, now)?;
            }
            return Ok(());
        }
        let env = Envelope::decode(&packet.body)?;
        let Some((ratchet, plain)) = self.open_envelope(&env, now)? else {
            return Ok(());
        };
        let peer = *ratchet.peer();
        if self.store.contact(&peer)?.is_none() {
            // Someone who has our card wrote first: show them as a request.
            self.store.add_contact(&Contact {
                identity: peer,
                name: UNKNOWN_NAME.into(),
                added_at: now,
                state: ContactState::Request,
                ..Default::default()
            })?;
            self.events.push_back(Event::ContactUpdated(peer));
        }
        let Ok(inner) = postcard::from_bytes::<Inner>(&plain) else {
            // A kind of message from a newer version: skip it, keep the link.
            return Ok(());
        };
        match inner {
            Inner::Receipt { packet_id } => return self.on_receipt(&peer, packet_id, now),
            // Live call signals are not queued, so they need no receipt.
            Inner::Signal { data } => {
                self.events.push_back(Event::Signal { peer, data });
                return Ok(());
            }
            _ => {}
        }
        self.store.set_seen_peer(&packet.id, &peer)?;
        match inner {
            Inner::Receipt { .. } | Inner::Signal { .. } => unreachable!("handled above"),
            Inner::Text { text, .. } => {
                let c = self.store.contact(&peer)?.expect("added above");
                if c.state == ContactState::Hidden {
                    self.store.set_contact_state(&peer, ContactState::Request)?;
                    self.events.push_back(Event::ContactUpdated(peer));
                }
                let id = self.store.add_message(
                    &peer,
                    false,
                    text.as_bytes(),
                    now,
                    MessageStatus::Received,
                    Some(&packet.id),
                )?;
                self.push_received(id)?;
            }
            Inner::Profile {
                version,
                name,
                about,
                avatar,
                bundle,
            } => self.on_profile(&peer, version, &name, &about, avatar, bundle)?,
            Inner::GroupInvite { id, name, members } => {
                self.on_invite(&peer, id, &name, members, now)?
            }
            Inner::GroupText { id, text, .. } => {
                if let Some(g) = self.store.group(&id)? {
                    if g.members.contains(&peer) && text.len() <= MAX_TEXT {
                        let mid = self.store.add_group_message(
                            &id,
                            &peer,
                            false,
                            text.as_bytes(),
                            now,
                            MessageStatus::Received,
                            Some(&packet.id),
                        )?;
                        self.push_received(mid)?;
                    }
                }
            }
            Inner::FileOffer {
                id,
                group,
                name,
                mime,
                size,
                hash,
                thumb,
                ..
            } => {
                self.on_file_offer(
                    &peer, &packet.id, id, group, &name, mime, size, hash, thumb, now,
                )?;
            }
            Inner::FileChunk { id, index, data } => {
                self.on_file_chunk(&peer, id, index, data)?;
            }
            Inner::GroupLeave { id } => {
                if let Some(mut g) = self.store.group(&id)? {
                    // If the owner leaves, the rest can still talk; the
                    // member list just cannot change any more.
                    g.members.retain(|m| *m != peer);
                    g.updated_at = now;
                    self.store.save_group(&g)?;
                    self.events.push_back(Event::GroupUpdated(id));
                }
            }
        }
        self.send_receipt(&peer, packet.id, now)
    }

    fn push_received(&mut self, id: i64) -> Result<()> {
        let msg = self.store.message(id)?.expect("just stored");
        self.events.push_back(Event::MessageReceived(msg));
        Ok(())
    }

    fn on_receipt(&mut self, peer: &PublicIdentity, packet_id: [u8; 16], now: i64) -> Result<()> {
        if self.on_file_receipt(peer, packet_id, now)? {
            return Ok(());
        }
        if let Some(m) = self.store.message_by_packet(&packet_id)? {
            let ours = m.outgoing && (m.peer == *peer || m.group.is_some());
            if ours && m.status != MessageStatus::Delivered {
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
        Ok(())
    }

    fn on_profile(
        &mut self,
        peer: &PublicIdentity,
        version: i64,
        name: &str,
        about: &str,
        avatar: Vec<u8>,
        bundle: PrekeyBundle,
    ) -> Result<()> {
        let Some(mut c) = self.store.contact(peer)? else {
            return Ok(());
        };
        if version <= c.profile_ver {
            return Ok(());
        }
        let Ok(name) = clean_name(name) else {
            return Ok(());
        };
        if about.len() > MAX_ABOUT || avatar.len() > MAX_AVATAR {
            return Ok(());
        }
        if bundle.identity == *peer && bundle.verify().is_ok() {
            c.bundle = Some(bundle);
        }
        c.name = name;
        c.about = about.to_string();
        c.avatar = (!avatar.is_empty()).then_some(avatar);
        c.profile_ver = version;
        self.store.add_contact(&c)?;
        self.events.push_back(Event::ContactUpdated(*peer));
        Ok(())
    }

    fn on_invite(
        &mut self,
        from: &PublicIdentity,
        id: [u8; 16],
        name: &str,
        members: Vec<(String, PrekeyBundle)>,
        now: i64,
    ) -> Result<()> {
        let old = self.store.group(&id)?;
        if old.as_ref().is_some_and(|g| g.owner != *from) || members.len() >= MAX_GROUP {
            return Ok(());
        }
        let Ok(name) = clean_name(name) else {
            return Ok(());
        };
        let me = self.me.public();
        let mut all = vec![*from];
        for (n, b) in members {
            let who = b.identity;
            if who == me {
                all.push(me);
                continue;
            }
            if b.verify().is_err() || all.contains(&who) {
                continue;
            }
            if self.store.contact(&who)?.is_none() {
                let Ok(n) = clean_name(&n) else { continue };
                self.store.add_contact(&Contact {
                    identity: who,
                    name: n,
                    bundle: Some(b),
                    added_at: now,
                    state: ContactState::Hidden,
                    ..Default::default()
                })?;
            }
            all.push(who);
        }
        if !all.contains(&me) {
            // We were removed from the group.
            if old.is_some() {
                self.store.remove_group(&id)?;
                self.clean_files()?;
                self.events.push_back(Event::GroupUpdated(id));
            }
            return Ok(());
        }
        self.store.save_group(&Group {
            id,
            name,
            owner: *from,
            members: all,
            created_at: old.map_or(now, |g| g.created_at),
            updated_at: now,
        })?;
        self.events.push_back(Event::GroupUpdated(id));
        Ok(())
    }

    /// A phone next to ours sent its card. Shown only if the card really
    /// is theirs (the Noise handshake proved who is on this link).
    fn on_touch(&mut self, body: &[u8], from: LinkId) -> Result<()> {
        let Some(peer) = self.link_peer(from) else {
            return Ok(());
        };
        let Ok(touch) = postcard::from_bytes::<Touch>(body) else {
            return Ok(());
        };
        let Ok(card) = ContactCard::from_text(&touch.card) else {
            return Ok(());
        };
        if *card.identity() != peer
            || touch.about.len() > MAX_ABOUT
            || touch.avatar.len() > MAX_AVATAR
        {
            return Ok(());
        }
        let is_contact = self
            .store
            .contact(&peer)?
            .is_some_and(|c| c.state == ContactState::Contact);
        self.events.push_back(Event::Touch {
            link: from,
            peer,
            name: card.name.clone(),
            about: touch.about.clone(),
            avatar: (!touch.avatar.is_empty()).then(|| touch.avatar.clone()),
            accept: touch.accept,
            is_contact,
        });
        self.touches.retain(|(p, _)| *p != peer);
        self.touches.push((peer, touch));
        if self.touches.len() > TOUCH_KEEP {
            self.touches.remove(0);
        }
        Ok(())
    }

    fn link_peer(&self, link: LinkId) -> Option<PublicIdentity> {
        match self.links.get(&link)?.state {
            LinkState::Open { peer, .. } => Some(peer),
            _ => None,
        }
    }

    /// Show our card to the phone on `link` (held right next to ours).
    /// `accept` tells them we agree to exchange contacts.
    pub fn send_touch(&mut self, link: LinkId, accept: bool) -> Result<()> {
        if self.link_peer(link).is_none() {
            return Err(NodeError::NotConnected);
        }
        let p = self.store.profile()?;
        let touch = Touch {
            card: self.my_card()?,
            about: p.about,
            avatar: p.avatar.unwrap_or_default(),
            accept,
        };
        let mut body = TOUCH_MAGIC.to_vec();
        body.extend(postcard::to_allocvec(&touch).map_err(|_| verse_core::Error::Malformed)?);
        self.send_on_link(link, &Packet::new(Kind::Announce, None, body))
    }

    /// Say yes to the exchange with `peer`, whose card came by touch: add
    /// them as a contact (with the name and picture they showed) and tell
    /// them, on any link we have to them.
    pub fn touch_accept(&mut self, peer: &PublicIdentity, now: i64) -> Result<Contact> {
        let touch = self
            .touches
            .iter()
            .rev()
            .find(|(p, _)| p == peer)
            .map(|(_, t)| t.clone())
            .ok_or(NodeError::UnknownContact)?;
        let mut contact = self.add_contact(&touch.card, now)?;
        if contact.profile_ver == 0 {
            contact.about = touch.about.clone();
            contact.avatar = (!touch.avatar.is_empty()).then(|| touch.avatar.clone());
            self.store.add_contact(&contact)?;
        }
        let links: Vec<LinkId> = self
            .links
            .iter()
            .filter(|(_, l)| matches!(&l.state, LinkState::Open { peer: p, .. } if p == peer))
            .map(|(id, _)| *id)
            .collect();
        if let Some(link) = links.first() {
            self.send_touch(*link, true)?;
        }
        self.events.push_back(Event::ContactUpdated(*peer));
        Ok(contact)
    }

    /// A neighbour told us how far its update channel goes: send it what
    /// it is missing.
    fn on_hello(&mut self, packet: &Packet, from: LinkId) -> Result<()> {
        let Ok(hello) = postcard::from_bytes::<Hello>(&packet.body) else {
            return Ok(());
        };
        let mut missing = self
            .store
            .channel_packets_after(hello.channel_head, CHANNEL_CATCH_UP)?;
        missing.reverse();
        for p in missing {
            self.send_on_link(from, &p)?;
        }
        Ok(())
    }

    /// Find the session an envelope belongs to and decrypt it. Headers do
    /// not name the sender, so we try the sessions we have, then a new one
    /// if the envelope starts a session. Anyone who has our card may start
    /// one; they show up as a message request.
    fn open_envelope(&self, env: &Envelope, now: i64) -> Result<Option<(Ratchet, Vec<u8>)>> {
        if let Some(init) = env.init {
            if let Some(mut r) = self.store.session(&init.sender)? {
                if let Ok(p) = r.decrypt(env) {
                    self.store.save_session(&r, now)?;
                    return Ok(Some((r, p)));
                }
            }
            if let Some(mut r) = self.store.old_session(&init.sender)? {
                if let Ok(p) = r.decrypt(env) {
                    self.store.save_old_session(&r, now)?;
                    return Ok(Some((r, p)));
                }
            }
            let Some(prekey) = self.store.prekey(init.prekey_id)? else {
                return Ok(None);
            };
            let Ok((r, p)) = Ratchet::accept(&self.me, &prekey, env) else {
                return Ok(None);
            };
            // We may have started our own session with them at the same
            // moment: keep it for their replies to what we already sent.
            self.store.archive_session(&init.sender)?;
            self.store.save_session(&r, now)?;
            return Ok(Some((r, p)));
        }
        for (mut r, old) in self.store.all_sessions()? {
            if let Ok(p) = r.decrypt(env) {
                if self.store.contact(r.peer())?.is_none() {
                    return Ok(None);
                }
                if old {
                    self.store.save_old_session(&r, now)?;
                } else {
                    self.store.save_session(&r, now)?;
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

/// Group fan-out goes on past members we cannot reach yet.
fn skip_unknown(e: NodeError) -> Result<()> {
    match e {
        NodeError::UnknownContact => Ok(()),
        e => Err(e),
    }
}
