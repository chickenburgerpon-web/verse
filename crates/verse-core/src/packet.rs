//! Wire format shared by every transport (BLE, Wi-Fi, LAN, internet).
//!
//! A packet is a small routing header plus an opaque, already-encrypted body.
//! Relays read only the header; they never see the content.

use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};

use crate::Error;

pub const PROTOCOL_VERSION: u8 = 1;
/// Max hops a packet may travel through the local mesh.
pub const MAX_TTL: u8 = 7;
/// Hard cap on an encoded packet, to bound memory on relays.
pub const MAX_PACKET_LEN: usize = 64 * 1024;

/// Plaintext is padded up to one of these sizes before encryption so that
/// ciphertext length leaks as little as possible about the content.
pub const PAD_BUCKETS: [usize; 4] = [256, 1024, 4096, 16 * 1024];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    /// End-to-end encrypted message for one recipient.
    Message,
    /// Encrypted delivery receipt; lets relays drop their stored copies.
    Ack,
    /// Presence announcement on the local mesh.
    Announce,
    /// Signed post of the update channel, spread to everyone.
    Channel,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Packet {
    pub version: u8,
    pub kind: Kind,
    /// Random id, used for de-duplication across the mesh.
    pub id: [u8; 16],
    /// Remaining hops; decremented by every relay.
    pub ttl: u8,
    /// Blinded recipient id (not the recipient's public key), if any.
    pub recipient: Option<[u8; 16]>,
    /// Opaque encrypted body.
    pub body: Vec<u8>,
}

impl Packet {
    pub fn new(kind: Kind, recipient: Option<[u8; 16]>, body: Vec<u8>) -> Self {
        let mut id = [0u8; 16];
        OsRng.fill_bytes(&mut id);
        Packet {
            version: PROTOCOL_VERSION,
            kind,
            id,
            ttl: MAX_TTL,
            recipient,
            body,
        }
    }

    pub fn encode(&self) -> Result<Vec<u8>, Error> {
        let bytes = postcard::to_allocvec(self).map_err(|_| Error::Malformed)?;
        if bytes.len() > MAX_PACKET_LEN {
            return Err(Error::TooLarge);
        }
        Ok(bytes)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_PACKET_LEN {
            return Err(Error::TooLarge);
        }
        let p: Packet = postcard::from_bytes(bytes).map_err(|_| Error::Malformed)?;
        if p.version != PROTOCOL_VERSION {
            return Err(Error::UnsupportedVersion(p.version));
        }
        if p.ttl > MAX_TTL {
            return Err(Error::Malformed);
        }
        Ok(p)
    }

    /// Copy for forwarding to the next hop, or `None` if the TTL is spent.
    pub fn forwarded(&self) -> Option<Self> {
        if self.ttl == 0 {
            return None;
        }
        let mut next = self.clone();
        next.ttl -= 1;
        Some(next)
    }
}

/// Pads `data` to the smallest bucket that fits it plus a 4-byte length.
pub fn pad(data: &[u8]) -> Result<Vec<u8>, Error> {
    let needed = data.len() + 4;
    let size = PAD_BUCKETS
        .iter()
        .copied()
        .find(|b| *b >= needed)
        .ok_or(Error::TooLarge)?;
    let mut out = Vec::with_capacity(size);
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(data);
    out.resize(size, 0);
    Ok(out)
}

pub fn unpad(padded: &[u8]) -> Result<Vec<u8>, Error> {
    if padded.len() < 4 || !PAD_BUCKETS.contains(&padded.len()) {
        return Err(Error::Malformed);
    }
    let len = u32::from_be_bytes([padded[0], padded[1], padded[2], padded[3]]) as usize;
    if len > padded.len() - 4 {
        return Err(Error::Malformed);
    }
    Ok(padded[4..4 + len].to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let p = Packet::new(Kind::Message, Some([9u8; 16]), vec![1, 2, 3]);
        let back = Packet::decode(&p.encode().unwrap()).unwrap();
        assert_eq!(p, back);
    }

    #[test]
    fn ttl_runs_out() {
        let mut p = Packet::new(Kind::Announce, None, vec![]);
        let mut hops = 0;
        while let Some(next) = p.forwarded() {
            p = next;
            hops += 1;
        }
        assert_eq!(hops, MAX_TTL as usize);
    }

    #[test]
    fn rejects_garbage_and_wrong_version() {
        assert!(Packet::decode(&[0xff; 10]).is_err());
        let mut p = Packet::new(Kind::Ack, None, vec![]);
        p.version = 99;
        let bytes = postcard::to_allocvec(&p).unwrap();
        assert!(matches!(
            Packet::decode(&bytes),
            Err(Error::UnsupportedVersion(99))
        ));
    }

    #[test]
    fn padding_hides_length() {
        assert_eq!(pad(b"hi").unwrap().len(), 256);
        assert_eq!(pad(&[0u8; 252]).unwrap().len(), 256);
        assert_eq!(pad(&[0u8; 253]).unwrap().len(), 1024);
        assert!(pad(&[0u8; 16 * 1024]).is_err());
        assert_eq!(unpad(&pad(b"hello").unwrap()).unwrap(), b"hello");
    }

    #[test]
    fn unpad_rejects_bad_length() {
        let mut p = pad(b"x").unwrap();
        p[0..4].copy_from_slice(&10_000u32.to_be_bytes());
        assert!(unpad(&p).is_err());
    }
}
