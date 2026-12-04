//! Verse core: the platform-independent heart of the Verse mesh messenger.
//!
//! Stage 1 covers identity keys, the shared packet format and encrypted
//! Noise sessions. Transports (BLE, Wi-Fi, internet) plug in on top later.

pub mod identity;
pub mod packet;
pub mod session;

pub use identity::{safety_number, Identity, PublicIdentity, Seed};
pub use packet::{Kind, Packet};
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
}
