//! Encrypted local storage for Verse, on SQLCipher.
//!
//! Everything a phone keeps lives in one database file encrypted with a
//! 256-bit key: the identity seed, prekeys, contacts, ratchet sessions,
//! message history and the store-and-forward queue. The key itself is meant
//! to come from the OS keystore (Android Keystore / iOS Keychain), never
//! from disk next to the file.

use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension};
use verse_core::{Identity, Packet, PrekeyBundle, PublicIdentity, Ratchet, Seed, SignedPrekey};
use zeroize::{Zeroize, ZeroizeOnDrop};

const SCHEMA_VERSION: i64 = 3;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("wrong database key, or the file is not a Verse database")]
    WrongKey,
    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("stored data is corrupt")]
    Corrupt,
    #[error("database was made by a newer Verse (schema {0})")]
    TooNew(i64),
    #[error(transparent)]
    Core(#[from] verse_core::Error),
}

pub type Result<T> = std::result::Result<T, StoreError>;

/// 256-bit database key. Wiped from memory on drop.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct StoreKey([u8; 32]);

impl StoreKey {
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        StoreKey(bytes)
    }

    fn pragma(&self, name: &str) -> String {
        format!("PRAGMA {name} = \"x'{}'\";", hex::encode(self.0))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageStatus {
    /// Written, waiting for any route to the recipient.
    Queued = 0,
    /// Handed to the mesh or a relay.
    Sent = 1,
    /// Recipient confirmed with an encrypted receipt.
    Delivered = 2,
    /// Incoming message.
    Received = 3,
}

impl MessageStatus {
    fn from_i64(v: i64) -> Result<Self> {
        Ok(match v {
            0 => Self::Queued,
            1 => Self::Sent,
            2 => Self::Delivered,
            3 => Self::Received,
            _ => return Err(StoreError::Corrupt),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Contact {
    pub identity: PublicIdentity,
    pub name: String,
    pub bundle: Option<PrekeyBundle>,
    pub added_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub id: i64,
    pub peer: PublicIdentity,
    pub outgoing: bool,
    pub body: Vec<u8>,
    pub at: i64,
    pub status: MessageStatus,
    /// Id of the packet that carried this message, if it went over the network.
    pub packet_id: Option<[u8; 16]>,
}

fn identity_bytes(p: &PublicIdentity) -> Vec<u8> {
    [p.sign.as_slice(), p.dh.as_slice()].concat()
}

fn identity_from(bytes: &[u8]) -> Result<PublicIdentity> {
    if bytes.len() != 64 {
        return Err(StoreError::Corrupt);
    }
    let mut sign = [0u8; 32];
    let mut dh = [0u8; 32];
    sign.copy_from_slice(&bytes[..32]);
    dh.copy_from_slice(&bytes[32..]);
    Ok(PublicIdentity { sign, dh })
}

/// The open, decrypted database. All times are Unix milliseconds supplied by
/// the caller, which keeps the store deterministic and easy to test.
pub struct Store {
    conn: Connection,
}

impl Store {
    pub fn open(path: impl AsRef<Path>, key: &StoreKey) -> Result<Self> {
        Self::setup(Connection::open(path)?, key)
    }

    pub fn open_in_memory(key: &StoreKey) -> Result<Self> {
        Self::setup(Connection::open_in_memory()?, key)
    }

    fn setup(conn: Connection, key: &StoreKey) -> Result<Self> {
        let mut pragma = key.pragma("key");
        let res = conn.execute_batch(&pragma);
        pragma.zeroize();
        res?;
        // With a wrong key SQLCipher only fails on the first real read.
        conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| {
            r.get::<_, i64>(0)
        })
        .map_err(|_| StoreError::WrongKey)?;
        conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA secure_delete = ON;")?;
        let store = Store { conn };
        store.migrate()?;
        Ok(store)
    }

    fn migrate(&self) -> Result<()> {
        let version: i64 = self
            .conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version > SCHEMA_VERSION {
            return Err(StoreError::TooNew(version));
        }
        if version < 1 {
            self.conn.execute_batch(
                "BEGIN;
                 CREATE TABLE meta (key TEXT PRIMARY KEY, value BLOB NOT NULL);
                 CREATE TABLE prekeys (
                     id INTEGER PRIMARY KEY,
                     data BLOB NOT NULL,
                     created_at INTEGER NOT NULL);
                 CREATE TABLE contacts (
                     identity BLOB PRIMARY KEY,
                     name TEXT NOT NULL,
                     bundle BLOB,
                     added_at INTEGER NOT NULL);
                 CREATE TABLE sessions (
                     peer BLOB PRIMARY KEY,
                     state BLOB NOT NULL,
                     updated_at INTEGER NOT NULL);
                 CREATE TABLE messages (
                     id INTEGER PRIMARY KEY AUTOINCREMENT,
                     peer BLOB NOT NULL,
                     outgoing INTEGER NOT NULL,
                     body BLOB NOT NULL,
                     at INTEGER NOT NULL,
                     status INTEGER NOT NULL);
                 CREATE INDEX messages_by_peer ON messages(peer, id);
                 CREATE TABLE packets (
                     id BLOB PRIMARY KEY,
                     recipient BLOB,
                     data BLOB NOT NULL,
                     expires_at INTEGER NOT NULL);
                 CREATE INDEX packets_by_recipient ON packets(recipient);
                 CREATE TABLE seen (id BLOB PRIMARY KEY, at INTEGER NOT NULL);
                 PRAGMA user_version = 1;
                 COMMIT;",
            )?;
        }
        if version < 2 {
            // Link each message to the packet that carries it, for receipts.
            self.conn.execute_batch(
                "BEGIN;
                 ALTER TABLE messages ADD COLUMN packet_id BLOB;
                 CREATE UNIQUE INDEX messages_by_packet ON messages(packet_id);
                 PRAGMA user_version = 2;
                 COMMIT;",
            )?;
        }
        if version < 3 {
            // Packets we carry for other people (mesh relaying).
            self.conn.execute_batch(
                "BEGIN;
                 ALTER TABLE packets ADD COLUMN relay INTEGER NOT NULL DEFAULT 0;
                 PRAGMA user_version = 3;
                 COMMIT;",
            )?;
        }
        Ok(())
    }

    /// Re-encrypt the whole database with a new key.
    pub fn change_key(&self, new_key: &StoreKey) -> Result<()> {
        let mut pragma = new_key.pragma("rekey");
        let res = self.conn.execute_batch(&pragma);
        pragma.zeroize();
        Ok(res?)
    }

    // ---- identity -------------------------------------------------------

    /// The user's identity, created on first call.
    pub fn identity(&self) -> Result<Identity> {
        let row: Option<Vec<u8>> = self
            .conn
            .query_row("SELECT value FROM meta WHERE key = 'seed'", [], |r| {
                r.get(0)
            })
            .optional()?;
        if let Some(mut bytes) = row {
            let arr: [u8; 32] = bytes
                .as_slice()
                .try_into()
                .map_err(|_| StoreError::Corrupt)?;
            bytes.zeroize();
            return Ok(Identity::from_seed(Seed::from_bytes(arr)));
        }
        let id = Identity::generate();
        self.conn.execute(
            "INSERT INTO meta (key, value) VALUES ('seed', ?1)",
            params![id.seed().as_bytes().as_slice()],
        )?;
        Ok(id)
    }

    /// Replace the identity with one restored from a backup seed.
    pub fn restore_identity(&self, seed: &Seed) -> Result<Identity> {
        self.conn.execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES ('seed', ?1)",
            params![seed.as_bytes().as_slice()],
        )?;
        Ok(Identity::from_seed(seed.clone()))
    }

    /// The name shown in our own contact card.
    pub fn profile_name(&self) -> Result<Option<String>> {
        let v: Option<Vec<u8>> = self
            .conn
            .query_row("SELECT value FROM meta WHERE key = 'name'", [], |r| {
                r.get(0)
            })
            .optional()?;
        v.map(|b| String::from_utf8(b).map_err(|_| StoreError::Corrupt))
            .transpose()
    }

    pub fn set_profile_name(&self, name: &str) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES ('name', ?1)",
            [name.as_bytes()],
        )?;
        Ok(())
    }

    // ---- prekeys --------------------------------------------------------

    pub fn save_prekey(&self, prekey: &SignedPrekey, now: i64) -> Result<()> {
        let data = postcard::to_allocvec(prekey).map_err(|_| StoreError::Corrupt)?;
        self.conn.execute(
            "INSERT OR REPLACE INTO prekeys (id, data, created_at) VALUES (?1, ?2, ?3)",
            params![prekey.id(), data, now],
        )?;
        Ok(())
    }

    pub fn prekey(&self, id: u32) -> Result<Option<SignedPrekey>> {
        let data: Option<Vec<u8>> = self
            .conn
            .query_row("SELECT data FROM prekeys WHERE id = ?1", [id], |r| r.get(0))
            .optional()?;
        data.map(|d| postcard::from_bytes(&d).map_err(|_| StoreError::Corrupt))
            .transpose()
    }

    /// The newest prekey, the one to publish in our contact card.
    pub fn current_prekey(&self) -> Result<Option<SignedPrekey>> {
        let id: Option<u32> = self
            .conn
            .query_row(
                "SELECT id FROM prekeys ORDER BY created_at DESC, id DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional()?;
        id.map(|id| self.prekey(id))
            .transpose()
            .map(Option::flatten)
    }

    /// Drop prekeys created before `before`, but always keep the newest one.
    pub fn prune_prekeys(&self, before: i64) -> Result<usize> {
        Ok(self.conn.execute(
            "DELETE FROM prekeys WHERE created_at < ?1 AND id <> \
             (SELECT id FROM prekeys ORDER BY created_at DESC, id DESC LIMIT 1)",
            [before],
        )?)
    }

    // ---- contacts -------------------------------------------------------

    pub fn add_contact(&self, contact: &Contact) -> Result<()> {
        let bundle = contact
            .bundle
            .map(|b| postcard::to_allocvec(&b).map_err(|_| StoreError::Corrupt))
            .transpose()?;
        self.conn.execute(
            "INSERT OR REPLACE INTO contacts (identity, name, bundle, added_at) \
             VALUES (?1, ?2, ?3, ?4)",
            params![
                identity_bytes(&contact.identity),
                contact.name,
                bundle,
                contact.added_at
            ],
        )?;
        Ok(())
    }

    pub fn contact(&self, identity: &PublicIdentity) -> Result<Option<Contact>> {
        self.conn
            .query_row(
                "SELECT identity, name, bundle, added_at FROM contacts WHERE identity = ?1",
                [identity_bytes(identity)],
                row_raw_contact,
            )
            .optional()?
            .map(contact_from_raw)
            .transpose()
    }

    pub fn contacts(&self) -> Result<Vec<Contact>> {
        let mut stmt = self
            .conn
            .prepare("SELECT identity, name, bundle, added_at FROM contacts ORDER BY name")?;
        let rows = stmt.query_map([], row_raw_contact)?;
        rows.map(|r| contact_from_raw(r?)).collect()
    }

    /// Remove a contact together with their session and message history.
    pub fn remove_contact(&self, identity: &PublicIdentity) -> Result<()> {
        let key = identity_bytes(identity);
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM contacts WHERE identity = ?1", [&key])?;
        tx.execute("DELETE FROM sessions WHERE peer = ?1", [&key])?;
        tx.execute("DELETE FROM messages WHERE peer = ?1", [&key])?;
        tx.commit()?;
        Ok(())
    }

    // ---- ratchet sessions ----------------------------------------------

    pub fn save_session(&self, session: &Ratchet, now: i64) -> Result<()> {
        let mut state = session.to_bytes()?;
        let res = self.conn.execute(
            "INSERT OR REPLACE INTO sessions (peer, state, updated_at) VALUES (?1, ?2, ?3)",
            params![identity_bytes(session.peer()), state, now],
        );
        state.zeroize();
        res?;
        Ok(())
    }

    pub fn session(&self, peer: &PublicIdentity) -> Result<Option<Ratchet>> {
        let state: Option<Vec<u8>> = self
            .conn
            .query_row(
                "SELECT state FROM sessions WHERE peer = ?1",
                [identity_bytes(peer)],
                |r| r.get(0),
            )
            .optional()?;
        match state {
            None => Ok(None),
            Some(mut s) => {
                let r = Ratchet::from_bytes(&s);
                s.zeroize();
                Ok(Some(r?))
            }
        }
    }

    /// All sessions, most recently used first. Used to find which contact an
    /// incoming message belongs to (headers do not name the sender).
    pub fn sessions(&self) -> Result<Vec<Ratchet>> {
        let mut stmt = self
            .conn
            .prepare("SELECT state FROM sessions ORDER BY updated_at DESC")?;
        let rows = stmt.query_map([], |r| r.get::<_, Vec<u8>>(0))?;
        rows.map(|r| {
            let mut s = r?;
            let out = Ratchet::from_bytes(&s);
            s.zeroize();
            Ok(out?)
        })
        .collect()
    }

    // ---- message history -----------------------------------------------

    pub fn add_message(
        &self,
        peer: &PublicIdentity,
        outgoing: bool,
        body: &[u8],
        at: i64,
        status: MessageStatus,
        packet_id: Option<&[u8; 16]>,
    ) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO messages (peer, outgoing, body, at, status, packet_id) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                identity_bytes(peer),
                outgoing,
                body,
                at,
                status as i64,
                packet_id.map(|p| p.as_slice())
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// The message carried by packet `packet_id`, if we have one.
    pub fn message_by_packet(&self, packet_id: &[u8; 16]) -> Result<Option<Message>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {MESSAGE_COLUMNS} FROM messages WHERE packet_id = ?1"
        ))?;
        let mut rows = stmt.query_map([packet_id.as_slice()], raw_message)?;
        rows.next().transpose()?.map(message_from_raw).transpose()
    }

    pub fn set_message_status(&self, id: i64, status: MessageStatus) -> Result<()> {
        self.conn.execute(
            "UPDATE messages SET status = ?2 WHERE id = ?1",
            params![id, status as i64],
        )?;
        Ok(())
    }

    /// Up to `limit` messages with `peer` older than `before_id` (or the
    /// newest ones if `None`), oldest first: one page of a chat screen.
    pub fn messages(
        &self,
        peer: &PublicIdentity,
        before_id: Option<i64>,
        limit: u32,
    ) -> Result<Vec<Message>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {MESSAGE_COLUMNS} FROM messages \
             WHERE peer = ?1 AND id < ?2 ORDER BY id DESC LIMIT ?3"
        ))?;
        let rows = stmt.query_map(
            params![identity_bytes(peer), before_id.unwrap_or(i64::MAX), limit],
            raw_message,
        )?;
        let mut out = rows
            .map(|r| message_from_raw(r?))
            .collect::<Result<Vec<_>>>()?;
        out.reverse();
        Ok(out)
    }

    // ---- store-and-forward queue ---------------------------------------

    /// Keep a packet (ours or one we carry for someone else) until it can be
    /// handed on. Returns false if it was already queued.
    pub fn queue_packet(&self, packet: &Packet, expires_at: i64) -> Result<bool> {
        let n = self.conn.execute(
            "INSERT OR IGNORE INTO packets (id, recipient, data, expires_at) VALUES (?1, ?2, ?3, ?4)",
            params![
                packet.id.as_slice(),
                packet.recipient.as_ref().map(|r| r.as_slice()),
                packet.encode()?,
                expires_at
            ],
        )?;
        Ok(n == 1)
    }

    /// Queued packets that have not expired, optionally only for one recipient.
    pub fn queued_packets(&self, recipient: Option<&[u8; 16]>, now: i64) -> Result<Vec<Packet>> {
        let mut stmt = self.conn.prepare(
            "SELECT data FROM packets WHERE expires_at > ?1 AND relay = 0 \
             AND (?2 IS NULL OR recipient = ?2) ORDER BY expires_at",
        )?;
        let rows = stmt.query_map(params![now, recipient.map(|r| r.as_slice())], |r| {
            r.get::<_, Vec<u8>>(0)
        })?;
        rows.map(|r| Ok(Packet::decode(&r?)?)).collect()
    }

    /// Keep a packet addressed to someone else, to pass it on later. At most
    /// `cap` such packets are kept; the oldest go first.
    pub fn queue_relay(&self, packet: &Packet, expires_at: i64, cap: usize) -> Result<bool> {
        let n = self.conn.execute(
            "INSERT OR IGNORE INTO packets (id, recipient, data, expires_at, relay) \
             VALUES (?1, ?2, ?3, ?4, 1)",
            params![
                packet.id.as_slice(),
                packet.recipient.as_ref().map(|r| r.as_slice()),
                packet.encode()?,
                expires_at
            ],
        )?;
        self.conn.execute(
            "DELETE FROM packets WHERE relay = 1 AND id NOT IN \
             (SELECT id FROM packets WHERE relay = 1 ORDER BY expires_at DESC LIMIT ?1)",
            [cap as i64],
        )?;
        Ok(n == 1)
    }

    /// Packets we carry for others, newest first.
    pub fn relay_packets(&self, now: i64) -> Result<Vec<Packet>> {
        let mut stmt = self.conn.prepare(
            "SELECT data FROM packets WHERE expires_at > ?1 AND relay = 1 \
             ORDER BY expires_at DESC",
        )?;
        let rows = stmt.query_map([now], |r| r.get::<_, Vec<u8>>(0))?;
        rows.map(|r| Ok(Packet::decode(&r?)?)).collect()
    }

    pub fn remove_packet(&self, id: &[u8; 16]) -> Result<()> {
        self.conn
            .execute("DELETE FROM packets WHERE id = ?1", [id.as_slice()])?;
        Ok(())
    }

    // ---- de-duplication -------------------------------------------------

    /// Record a packet id. Returns true the first time, false for a repeat,
    /// so the mesh does not process or re-broadcast the same packet twice.
    pub fn mark_seen(&self, id: &[u8; 16], now: i64) -> Result<bool> {
        let n = self.conn.execute(
            "INSERT OR IGNORE INTO seen (id, at) VALUES (?1, ?2)",
            params![id.as_slice(), now],
        )?;
        Ok(n == 1)
    }

    /// Housekeeping: forget old seen-ids and drop expired packets.
    pub fn prune(&self, seen_before: i64, now: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM seen WHERE at < ?1", [seen_before])?;
        self.conn
            .execute("DELETE FROM packets WHERE expires_at <= ?1", [now])?;
        Ok(())
    }
}

const MESSAGE_COLUMNS: &str = "id, peer, outgoing, body, at, status, packet_id";

type RawMessage = (i64, Vec<u8>, bool, Vec<u8>, i64, i64, Option<Vec<u8>>);

fn raw_message(r: &rusqlite::Row<'_>) -> rusqlite::Result<RawMessage> {
    Ok((
        r.get(0)?,
        r.get(1)?,
        r.get(2)?,
        r.get(3)?,
        r.get(4)?,
        r.get(5)?,
        r.get(6)?,
    ))
}

fn message_from_raw(
    (id, peer, outgoing, body, at, status, packet_id): RawMessage,
) -> Result<Message> {
    Ok(Message {
        id,
        peer: identity_from(&peer)?,
        outgoing,
        body,
        at,
        status: MessageStatus::from_i64(status)?,
        packet_id: packet_id
            .map(|p| p.as_slice().try_into().map_err(|_| StoreError::Corrupt))
            .transpose()?,
    })
}

type RawContact = (Vec<u8>, String, Option<Vec<u8>>, i64);

fn row_raw_contact(r: &rusqlite::Row<'_>) -> rusqlite::Result<RawContact> {
    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
}

fn contact_from_raw((identity, name, bundle, added_at): RawContact) -> Result<Contact> {
    Ok(Contact {
        identity: identity_from(&identity)?,
        name,
        bundle: bundle
            .map(|b| postcard::from_bytes(&b).map_err(|_| StoreError::Corrupt))
            .transpose()?,
        added_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use verse_core::{Kind, Ratchet};

    fn key(b: u8) -> StoreKey {
        StoreKey::from_bytes([b; 32])
    }

    fn mem() -> Store {
        Store::open_in_memory(&key(1)).unwrap()
    }

    #[test]
    fn file_is_encrypted_and_needs_the_key() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("verse.db");
        let me = {
            let s = Store::open(&path, &key(1)).unwrap();
            let me = s.identity().unwrap().public();
            s.add_message(&me, true, b"VERY-SECRET-TEXT", 1, MessageStatus::Sent, None)
                .unwrap();
            me
        };
        let raw = std::fs::read(&path).unwrap();
        assert!(!raw.windows(16).any(|w| w == b"VERY-SECRET-TEXT"));
        assert!(!raw.starts_with(b"SQLite format 3"));

        assert!(matches!(
            Store::open(&path, &key(2)),
            Err(StoreError::WrongKey)
        ));

        let s = Store::open(&path, &key(1)).unwrap();
        assert_eq!(s.identity().unwrap().public(), me);
        assert_eq!(
            s.messages(&me, None, 10).unwrap()[0].body,
            b"VERY-SECRET-TEXT"
        );
    }

    #[test]
    fn change_key_works() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("verse.db");
        let me = {
            let s = Store::open(&path, &key(1)).unwrap();
            s.change_key(&key(3)).unwrap();
            s.identity().unwrap().public()
        };
        assert!(matches!(
            Store::open(&path, &key(1)),
            Err(StoreError::WrongKey)
        ));
        let s = Store::open(&path, &key(3)).unwrap();
        assert_eq!(s.identity().unwrap().public(), me);
    }

    #[test]
    fn identity_is_stable_and_restorable() {
        let s = mem();
        assert_eq!(s.profile_name().unwrap(), None);
        s.set_profile_name("Миша").unwrap();
        assert_eq!(s.profile_name().unwrap().as_deref(), Some("Миша"));
        let a = s.identity().unwrap();
        assert_eq!(s.identity().unwrap().public(), a.public());
        let seed = Seed::from_bytes([5; 32]);
        let restored = s.restore_identity(&seed).unwrap();
        assert_eq!(s.identity().unwrap().public(), restored.public());
    }

    #[test]
    fn contacts_and_prekeys() {
        let s = mem();
        let bob = Identity::generate();
        let pk = SignedPrekey::generate(1);
        let c = Contact {
            identity: bob.public(),
            name: "Боб".into(),
            bundle: Some(pk.bundle(&bob)),
            added_at: 10,
        };
        s.add_contact(&c).unwrap();
        assert_eq!(s.contact(&bob.public()).unwrap(), Some(c.clone()));
        assert_eq!(s.contacts().unwrap(), vec![c]);

        s.save_prekey(&SignedPrekey::generate(1), 100).unwrap();
        s.save_prekey(&SignedPrekey::generate(2), 200).unwrap();
        assert_eq!(s.current_prekey().unwrap().unwrap().id(), 2);
        assert_eq!(s.prune_prekeys(1000).unwrap(), 1);
        assert!(s.prekey(1).unwrap().is_none());
        assert!(s.prekey(2).unwrap().is_some());

        s.remove_contact(&bob.public()).unwrap();
        assert!(s.contacts().unwrap().is_empty());
    }

    #[test]
    fn ratchet_session_persists_between_restarts() {
        let alice_id = Identity::generate();
        let bob_store = mem();
        let bob_id = bob_store.identity().unwrap();
        let pk = SignedPrekey::generate(1);
        bob_store.save_prekey(&pk, 0).unwrap();

        let mut alice = Ratchet::initiate(&alice_id, &pk.bundle(&bob_id)).unwrap();
        let first = alice.encrypt(b"one").unwrap();
        let second = alice.encrypt(b"two").unwrap();

        let stored_pk = bob_store
            .prekey(first.init.unwrap().prekey_id)
            .unwrap()
            .unwrap();
        let (bob, _) = Ratchet::accept(&bob_id, &stored_pk, &first).unwrap();
        bob_store.save_session(&bob, 1).unwrap();
        drop(bob);

        let mut bob = bob_store.session(&alice_id.public()).unwrap().unwrap();
        assert_eq!(bob.decrypt(&second).unwrap(), b"two");
    }

    #[test]
    fn message_paging() {
        let s = mem();
        let peer = Identity::generate().public();
        let other = Identity::generate().public();
        for i in 0..5 {
            s.add_message(
                &peer,
                i % 2 == 0,
                format!("m{i}").as_bytes(),
                i,
                MessageStatus::Received,
                None,
            )
            .unwrap();
        }
        s.add_message(&other, true, b"x", 0, MessageStatus::Queued, Some(&[4; 16]))
            .unwrap();
        let m = s.message_by_packet(&[4; 16]).unwrap().unwrap();
        assert_eq!((m.peer, m.packet_id), (other, Some([4; 16])));
        assert!(s.message_by_packet(&[5; 16]).unwrap().is_none());
        let page = s.messages(&peer, None, 3).unwrap();
        assert_eq!(
            page.iter().map(|m| m.body.clone()).collect::<Vec<_>>(),
            vec![b"m2".to_vec(), b"m3".to_vec(), b"m4".to_vec()]
        );
        let older = s.messages(&peer, Some(page[0].id), 10).unwrap();
        assert_eq!(older.len(), 2);
        s.set_message_status(page[2].id, MessageStatus::Delivered)
            .unwrap();
        assert_eq!(
            s.messages(&peer, None, 1).unwrap()[0].status,
            MessageStatus::Delivered
        );
    }

    #[test]
    fn packet_queue_and_dedup() {
        let s = mem();
        let to = [7u8; 16];
        let p1 = Packet::new(Kind::Message, Some(to), vec![1]);
        let p2 = Packet::new(Kind::Message, Some([8u8; 16]), vec![2]);
        assert!(s.queue_packet(&p1, 100).unwrap());
        assert!(!s.queue_packet(&p1, 100).unwrap());
        s.queue_packet(&p2, 50).unwrap();
        assert_eq!(s.queued_packets(Some(&to), 0).unwrap(), vec![p1.clone()]);
        assert_eq!(s.queued_packets(None, 60).unwrap(), vec![p1.clone()]);
        s.prune(0, 60).unwrap();
        assert_eq!(s.queued_packets(None, 0).unwrap().len(), 1);
        s.remove_packet(&p1.id).unwrap();
        assert!(s.queued_packets(None, 0).unwrap().is_empty());

        assert!(s.mark_seen(&p1.id, 10).unwrap());
        assert!(!s.mark_seen(&p1.id, 11).unwrap());
        s.prune(20, 0).unwrap();
        assert!(s.mark_seen(&p1.id, 30).unwrap());
    }
}
