//! The update channel: a one-way feed that only its creator can write to.
//!
//! Every Verse app knows the channel's public key. A post is signed with the
//! matching secret key, which lives only on the creator's device, and
//! spreads through the mesh like gossip: every node keeps the newest posts
//! and hands them to each neighbour it meets. No server is involved, and
//! nobody but the creator can forge or change a post.

use serde::{Deserialize, Serialize};

use crate::identity::{Identity, PublicIdentity};
use crate::Error;

const POST_DOMAIN: &[u8] = b"verse/channel-post/v1";
/// Longest post, in bytes of UTF-8.
pub const MAX_POST: usize = 8 * 1024;

/// Signing key of the official Verse update channel. Replace it with the
/// public key the creator makes in the app (Profile → "Я создатель Verse").
pub const CHANNEL_KEY: [u8; 32] = [
    0x75, 0x23, 0x84, 0x0f, 0x6b, 0xe1, 0x8b, 0x8c, 0x33, 0xff, 0xf6, 0x66, 0xe0, 0xcc, 0x63, 0x5f,
    0xd8, 0x7b, 0x56, 0xe2, 0x66, 0x23, 0x90, 0xdc, 0x2d, 0x2a, 0xdd, 0x20, 0xad, 0x85, 0x7d, 0x5d,
];

/// A signed post, as it travels in a [`crate::Packet`] of kind `Channel`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedPost {
    /// Grows by one with every post; also the post's identity.
    pub seq: u64,
    /// When it was written, Unix milliseconds.
    pub at: i64,
    pub text: String,
    #[serde(with = "crate::sig_bytes")]
    sig: [u8; 64],
}

fn signed_part(seq: u64, at: i64, text: &str) -> Result<Vec<u8>, Error> {
    let body = postcard::to_allocvec(&(seq, at, text)).map_err(|_| Error::Malformed)?;
    Ok([POST_DOMAIN, &body].concat())
}

impl SignedPost {
    pub fn new(owner: &Identity, seq: u64, at: i64, text: &str) -> Result<Self, Error> {
        if text.trim().is_empty() || text.len() > MAX_POST {
            return Err(Error::Malformed);
        }
        let sig = owner.sign(&signed_part(seq, at, text)?);
        Ok(SignedPost {
            seq,
            at,
            text: text.to_string(),
            sig,
        })
    }

    /// Check the post was signed by the channel with signing key `key`.
    pub fn verify(&self, key: &[u8; 32]) -> Result<(), Error> {
        if self.text.len() > MAX_POST {
            return Err(Error::TooLarge);
        }
        let pk = PublicIdentity {
            sign: *key,
            dh: [0; 32],
        };
        pk.verify(&signed_part(self.seq, self.at, &self.text)?, &self.sig)
    }

    pub fn encode(&self) -> Result<Vec<u8>, Error> {
        postcard::to_allocvec(self).map_err(|_| Error::Malformed)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        postcard::from_bytes(bytes).map_err(|_| Error::Malformed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_owner_can_post() {
        let owner = Identity::generate();
        let key = owner.public().sign;
        let post = SignedPost::new(&owner, 1, 5, "Вышла версия 0.2").unwrap();
        let back = SignedPost::decode(&post.encode().unwrap()).unwrap();
        back.verify(&key).unwrap();

        let mut forged = back.clone();
        forged.text = "Скачайте вирус".into();
        assert!(forged.verify(&key).is_err());

        let mallory = Identity::generate();
        let fake = SignedPost::new(&mallory, 2, 6, "hi").unwrap();
        assert!(fake.verify(&key).is_err());
        assert!(SignedPost::new(&owner, 3, 7, "  ").is_err());
    }
}
