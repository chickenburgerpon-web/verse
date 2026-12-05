//! Verse core: the platform-independent heart of the Verse mesh messenger.
//!
//! Stage 1 covers identity keys, the shared packet format and encrypted
//! Noise sessions. Transports (BLE, Wi-Fi, internet) plug in on top later.

pub mod channel;
pub mod contact;
pub mod frame;
pub mod identity;
pub mod packet;
pub mod ratchet;
pub mod session;

pub use channel::{SignedPost, CHANNEL_KEY};
pub use contact::ContactCard;
pub use frame::{Fragmenter, Reassembler};
pub use identity::{safety_number, Identity, PublicIdentity, Seed, MAILBOX_PERIOD_MS};
pub use packet::{Kind, Packet};
pub use ratchet::{Envelope, PrekeyBundle, Ratchet, SignedPrekey};
pub use session::{Handshake, Session};

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Error {
    #[error("invalid public key")]
    BadKey,
    #[error("signature does not verify")]
    BadSignature,
    #[error("malformed data")]
    Malformed,
    #[error("data too large")]
    TooLarge,
    #[error("unsupported protocol version {0}")]
    UnsupportedVersion(u8),
    #[error("noise protocol error")]
    Noise,
    #[error("handshake not finished")]
    HandshakeIncomplete,
    #[error("peer is not the expected contact")]
    UnexpectedPeer,
    #[error("message cannot be decrypted")]
    Decrypt,
    #[error("too many skipped messages")]
    TooManySkipped,
    #[error("not a session-starting message")]
    NotInitMessage,
}

/// Serde helper for 64-byte signatures (serde only derives arrays up to 32).
pub(crate) mod sig_bytes {
    use serde::{de::Error, Deserialize, Deserializer, Serializer};
    pub fn serialize<S: Serializer>(v: &[u8; 64], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_bytes(v)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<[u8; 64], D::Error> {
        let v: &[u8] = Deserialize::deserialize(d)?;
        v.try_into()
            .map_err(|_| D::Error::custom("signature must be 64 bytes"))
    }
}
