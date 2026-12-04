//! Splitting link messages into pieces that fit one Bluetooth write, and
//! putting them back together on the other side.
//!
//! A BLE write carries between 20 and ~512 bytes depending on the phones,
//! while one link message can be up to 64 KiB. Every fragment starts with a
//! 6-byte header: message sequence number, fragment index and fragment count
//! (all big-endian u16).

use std::collections::HashMap;

use crate::Error;

pub const HEADER_LEN: usize = 6;
/// Smallest usable BLE payload (ATT MTU 23 minus 3 bytes of ATT header).
pub const MIN_MTU: usize = 20;
/// Largest message we reassemble; matches the Noise message limit.
pub const MAX_MESSAGE: usize = 65_535;
/// Partially received messages kept per link at once.
pub const MAX_PARTIAL: usize = 8;
/// Drop a half-received message after this long without completion.
pub const PARTIAL_TIMEOUT_MS: i64 = 30_000;

#[derive(Default)]
pub struct Fragmenter {
    next_seq: u16,
}

impl Fragmenter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Split `data` into fragments of at most `mtu` bytes each.
    pub fn split(&mut self, data: &[u8], mtu: usize) -> Result<Vec<Vec<u8>>, Error> {
        if mtu < MIN_MTU {
            return Err(Error::Malformed);
        }
        if data.is_empty() || data.len() > MAX_MESSAGE {
            return Err(Error::TooLarge);
        }
        let chunk = mtu - HEADER_LEN;
        let total = data.len().div_ceil(chunk);
        let total16 = u16::try_from(total).map_err(|_| Error::TooLarge)?;
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1);
        Ok(data
            .chunks(chunk)
            .enumerate()
            .map(|(i, piece)| {
                let mut f = Vec::with_capacity(HEADER_LEN + piece.len());
                f.extend_from_slice(&seq.to_be_bytes());
                f.extend_from_slice(&(i as u16).to_be_bytes());
                f.extend_from_slice(&total16.to_be_bytes());
                f.extend_from_slice(piece);
                f
            })
            .collect())
    }
}

struct Partial {
    pieces: Vec<Option<Vec<u8>>>,
    have: usize,
    bytes: usize,
    started: i64,
}

#[derive(Default)]
pub struct Reassembler {
    partial: HashMap<u16, Partial>,
}

impl Reassembler {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed one received fragment. Returns the whole message once its last
    /// piece arrives. Fragments may come in any order.
    pub fn push(&mut self, frag: &[u8], now: i64) -> Result<Option<Vec<u8>>, Error> {
        self.partial
            .retain(|_, p| now - p.started < PARTIAL_TIMEOUT_MS);
        if frag.len() <= HEADER_LEN {
            return Err(Error::Malformed);
        }
        let seq = u16::from_be_bytes([frag[0], frag[1]]);
        let idx = u16::from_be_bytes([frag[2], frag[3]]) as usize;
        let total = u16::from_be_bytes([frag[4], frag[5]]) as usize;
        let body = &frag[HEADER_LEN..];
        if total == 0 || idx >= total || total * (MIN_MTU - HEADER_LEN) > MAX_MESSAGE * 2 {
            return Err(Error::Malformed);
        }
        if total == 1 {
            return Ok(Some(body.to_vec()));
        }
        if !self.partial.contains_key(&seq) && self.partial.len() >= MAX_PARTIAL {
            // Too many unfinished messages: forget the oldest one.
            if let Some(oldest) = self
                .partial
                .iter()
                .min_by_key(|(_, p)| p.started)
                .map(|(k, _)| *k)
            {
                self.partial.remove(&oldest);
            }
        }
        let p = self.partial.entry(seq).or_insert_with(|| Partial {
            pieces: vec![None; total],
            have: 0,
            bytes: 0,
            started: now,
        });
        if p.pieces.len() != total {
            self.partial.remove(&seq);
            return Err(Error::Malformed);
        }
        if p.pieces[idx].is_none() {
            p.bytes += body.len();
            if p.bytes > MAX_MESSAGE {
                self.partial.remove(&seq);
                return Err(Error::TooLarge);
            }
            p.pieces[idx] = Some(body.to_vec());
            p.have += 1;
        }
        if p.have < total {
            return Ok(None);
        }
        let p = self.partial.remove(&seq).expect("present");
        Ok(Some(p.pieces.into_iter().flatten().flatten().collect()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_and_join_in_any_order() {
        let data: Vec<u8> = (0..5000u32).map(|i| i as u8).collect();
        let mut f = Fragmenter::new();
        let mut frags = f.split(&data, 185).unwrap();
        assert!(frags.iter().all(|x| x.len() <= 185));
        frags.reverse();
        let mut r = Reassembler::new();
        let mut out = None;
        for fr in &frags {
            if let Some(m) = r.push(fr, 0).unwrap() {
                out = Some(m);
            }
        }
        assert_eq!(out.unwrap(), data);
    }

    #[test]
    fn interleaved_messages_and_duplicates() {
        let mut f = Fragmenter::new();
        let a = f.split(&[1u8; 100], 20).unwrap();
        let b = f.split(&[2u8; 100], 20).unwrap();
        let mut r = Reassembler::new();
        let mut done = vec![];
        for (x, y) in a.iter().zip(b.iter()) {
            for fr in [x, y, x] {
                if let Some(m) = r.push(fr, 0).unwrap() {
                    done.push(m);
                }
            }
        }
        assert_eq!(done, vec![vec![1u8; 100], vec![2u8; 100]]);
    }

    #[test]
    fn small_message_is_one_fragment() {
        let mut f = Fragmenter::new();
        let frags = f.split(b"hi", 512).unwrap();
        assert_eq!(frags.len(), 1);
        assert_eq!(
            Reassembler::new().push(&frags[0], 0).unwrap().unwrap(),
            b"hi"
        );
    }

    #[test]
    fn stale_partials_expire_and_garbage_fails() {
        let mut f = Fragmenter::new();
        let frags = f.split(&[9u8; 50], 20).unwrap();
        let mut r = Reassembler::new();
        assert!(r.push(&frags[0], 0).unwrap().is_none());
        // Rest arrives too late: the first piece was dropped.
        for fr in &frags[1..] {
            assert!(r.push(fr, PARTIAL_TIMEOUT_MS + 1).unwrap().is_none());
        }
        assert!(r.push(&[0, 0, 5, 0, 1, 0, 1], 0).is_err());
        assert!(r.push(&[0, 1], 0).is_err());
        assert!(f.split(&[], 100).is_err());
        assert!(f.split(b"x", 10).is_err());
    }
}
