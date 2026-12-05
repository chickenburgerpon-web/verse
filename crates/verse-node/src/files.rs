//! Files, photos and videos.
//!
//! A file travels as one `FileOffer` (name, size, hash, small preview)
//! followed by `FileChunk`s, each its own end-to-end encrypted packet that
//! is queued, retried and confirmed like a text message. The sender starts
//! the chunks only after the offer is confirmed, and keeps at most
//! [`FILE_WINDOW`] unconfirmed chunks per recipient, so a big video neither
//! floods the queue nor the neighbours that carry it on.
//!
//! The bytes live in files on disk next to the database (the sender keeps
//! its own copy, so the chat still shows it after the original is gone).
//! An incoming file is written into `<name>.part` and renamed once every
//! chunk is there and the SHA-256 matches.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use verse_store::{FileRecord, FileSend, FileState};

use super::*;

/// Bytes of file data in one chunk. With the chunk header it still fits the
/// largest padding bucket (16 KB) of one ratchet message.
pub const FILE_CHUNK: usize = 16_000;
/// Largest file we send or accept.
pub const MAX_FILE: u64 = 200 * 1024 * 1024;
/// Largest preview picture.
pub const MAX_THUMB: usize = 10 * 1024;
/// Unconfirmed chunks in flight per recipient.
pub const FILE_WINDOW: u32 = 64;
/// Longest file name, in bytes.
const MAX_FILE_NAME: usize = 120;
const MAX_MIME: usize = 100;
/// `idx` of the offer packet in the file-packet list.
const OFFER_IDX: i64 = -1;

/// Who a file goes to.
#[derive(Clone, Copy, Debug)]
pub enum FileTarget {
    Contact(PublicIdentity),
    Group([u8; 16]),
}

/// What the app passes in to send a file.
#[derive(Clone, Debug, Default)]
pub struct OutgoingFile {
    /// Where the file is now; it is copied into Verse's own folder.
    pub path: PathBuf,
    /// Name to show (defaults to the file name of `path`).
    pub name: Option<String>,
    pub mime: String,
    /// Small JPEG preview made by the app, if any.
    pub thumb: Option<Vec<u8>>,
    /// `path` is a temporary copy the app made: move it instead of copying
    /// again (saves time and space for big videos).
    pub take: bool,
}

fn chunk_count(size: u64) -> u32 {
    size.div_ceil(FILE_CHUNK as u64) as u32
}

fn hex16(id: &[u8; 16]) -> String {
    id.iter().map(|b| format!("{b:02x}")).collect()
}

/// A file name that is safe on every platform: no folders, no reserved
/// characters, not empty, not too long.
pub fn safe_file_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let mut out: String = base
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    out = out
        .trim()
        .trim_start_matches('.')
        .trim_end_matches('.')
        .to_string();
    if out.len() > MAX_FILE_NAME {
        // Cut the name, keep a short extension.
        let ext = match out.rfind('.') {
            Some(i) if out.len() - i <= 16 => out[i..].to_string(),
            _ => String::new(),
        };
        let mut cut = MAX_FILE_NAME - ext.len();
        while !out.is_char_boundary(cut) {
            cut -= 1;
        }
        out = format!("{}{ext}", &out[..cut]);
    }
    if out.is_empty() {
        "file".into()
    } else {
        out
    }
}

fn part_path(path: &str) -> PathBuf {
    PathBuf::from(format!("{path}.part"))
}

fn io_err(_: std::io::Error) -> NodeError {
    NodeError::File
}

fn read_chunk(path: &Path, index: u32, size: u64) -> std::io::Result<Vec<u8>> {
    let start = index as u64 * FILE_CHUNK as u64;
    let len = (size - start).min(FILE_CHUNK as u64) as usize;
    let mut f = File::open(path)?;
    f.seek(SeekFrom::Start(start))?;
    let mut buf = vec![0u8; len];
    f.read_exact(&mut buf)?;
    Ok(buf)
}

fn hash_file(path: &Path) -> std::io::Result<[u8; 32]> {
    let mut f = File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().into())
}

impl Node {
    /// Folder for files. Set automatically next to the database by
    /// [`Node::open`]; without one, files can be neither sent nor received.
    pub fn set_files_dir(&mut self, dir: impl Into<PathBuf>) {
        self.files_dir = Some(dir.into());
    }

    fn file_folder(&self, id: &[u8; 16]) -> Result<PathBuf> {
        let dir = self.files_dir.as_ref().ok_or(NodeError::File)?;
        let d = dir.join(hex16(id));
        fs::create_dir_all(&d).map_err(io_err)?;
        Ok(d)
    }

    /// Send a file (photo, video, anything) to a contact or a group. It is
    /// copied into Verse's folder, shown in the chat right away and sent
    /// piece by piece; [`Event::FileProgress`] reports progress.
    pub fn send_file(&mut self, to: FileTarget, file: OutgoingFile, now: i64) -> Result<i64> {
        let meta = fs::metadata(&file.path).map_err(io_err)?;
        let size = meta.len();
        if !meta.is_file() || size == 0 || size > MAX_FILE {
            return Err(NodeError::TooLong);
        }
        if file.thumb.as_ref().is_some_and(|t| t.len() > MAX_THUMB) || file.mime.len() > MAX_MIME {
            return Err(NodeError::TooLong);
        }
        let name = safe_file_name(file.name.as_deref().unwrap_or_else(|| {
            file.path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("file")
        }));
        let me = self.me.public();
        let (recipients, group) = match to {
            FileTarget::Contact(peer) => {
                let c = self
                    .store
                    .contact(&peer)?
                    .ok_or(NodeError::UnknownContact)?;
                if c.state != ContactState::Contact {
                    self.store.set_contact_state(&peer, ContactState::Contact)?;
                }
                (vec![peer], None)
            }
            FileTarget::Group(id) => {
                let g = self.store.group(&id)?.ok_or(NodeError::UnknownGroup)?;
                let members: Vec<_> = g.members.into_iter().filter(|m| *m != me).collect();
                (members, Some(id))
            }
        };

        let mut id = [0u8; 16];
        OsRng.fill_bytes(&mut id);
        let dest = self.file_folder(&id)?.join(&name);
        if !(file.take && fs::rename(&file.path, &dest).is_ok()) {
            fs::copy(&file.path, &dest).map_err(io_err)?;
            if file.take {
                let _ = fs::remove_file(&file.path);
            }
        }
        let hash = hash_file(&dest).map_err(io_err)?;
        let size = fs::metadata(&dest).map_err(io_err)?.len();
        let chunks = chunk_count(size);

        let msg = match group {
            Some(g) => self.store.add_group_message(
                &g,
                &me,
                true,
                b"",
                now,
                MessageStatus::Queued,
                None,
            )?,
            None => self.store.add_message(
                &recipients[0],
                true,
                b"",
                now,
                MessageStatus::Queued,
                None,
            )?,
        };
        self.store.set_message_file(msg, &id)?;
        self.store.save_file(&FileRecord {
            id,
            message_id: msg,
            outgoing: true,
            name: name.clone(),
            mime: file.mime.clone(),
            size,
            chunks,
            hash,
            path: dest.to_string_lossy().into_owned(),
            thumb: file.thumb.clone(),
            have: Vec::new(),
            done: 0,
            state: FileState::Complete,
        })?;

        let offer = Inner::FileOffer {
            id,
            group,
            name,
            mime: file.mime,
            size,
            hash,
            thumb: file.thumb.unwrap_or_default(),
            sent_at: now,
        };
        for peer in recipients {
            self.send_profile_if_needed(&peer, now)
                .or_else(skip_unknown)?;
            let packet = match self.seal(&peer, &offer, now) {
                Ok(p) => p,
                Err(NodeError::UnknownContact) if group.is_some() => continue,
                Err(e) => return Err(e),
            };
            self.store
                .save_file_send(&id, &peer, &FileSend::default())?;
            self.store
                .add_file_packet(&packet.id, &id, &peer, OFFER_IDX)?;
            // So that the message shows "sent" once the offer leaves.
            self.store.link_packet(&packet.id, msg)?;
            self.dispatch(&peer, &packet, now)?;
        }
        Ok(msg)
    }

    /// A receipt for one of our file packets. Returns false if the packet
    /// was not a file packet.
    pub(crate) fn on_file_receipt(
        &mut self,
        peer: &PublicIdentity,
        packet_id: [u8; 16],
        now: i64,
    ) -> Result<bool> {
        let Some((fid, to, idx)) = self.store.take_file_packet(&packet_id)? else {
            return Ok(false);
        };
        self.store.remove_packet(&packet_id)?;
        self.last_sent.remove(&packet_id);
        if to != *peer {
            return Ok(true);
        }
        let (Some(mut send), Some(mut f)) =
            (self.store.file_send(&fid, peer)?, self.store.file(&fid)?)
        else {
            return Ok(true);
        };
        if idx == OFFER_IDX {
            send.offered = true;
        } else {
            send.acked = (send.acked + 1).min(f.chunks);
        }
        self.store.save_file_send(&fid, peer, &send)?;
        if send.acked > f.done || (idx == OFFER_IDX && f.done == 0) {
            f.done = f.done.max(send.acked);
            self.store.save_file(&f)?;
            self.events.push_back(Event::FileProgress {
                message: f.message_id,
                done: f.done,
                total: f.chunks,
                state: f.state,
            });
        }
        if send.acked >= f.chunks {
            if let Some(m) = self.store.message(f.message_id)? {
                if m.status != MessageStatus::Delivered {
                    self.store
                        .set_message_status(m.id, MessageStatus::Delivered)?;
                    self.events.push_back(Event::MessageStatus {
                        id: m.id,
                        status: MessageStatus::Delivered,
                    });
                }
            }
        }
        self.pump_file(&fid, peer, now)?;
        Ok(true)
    }

    /// Send more chunks of `fid` to `peer`, up to the window.
    fn pump_file(&mut self, fid: &[u8; 16], peer: &PublicIdentity, now: i64) -> Result<()> {
        let (Some(mut send), Some(mut f)) =
            (self.store.file_send(fid, peer)?, self.store.file(fid)?)
        else {
            return Ok(());
        };
        if !send.offered || f.state == FileState::Failed {
            return Ok(());
        }
        while send.next < f.chunks && send.next - send.acked.min(send.next) < FILE_WINDOW {
            let data = match read_chunk(Path::new(&f.path), send.next, f.size) {
                Ok(d) => d,
                Err(_) => {
                    // The file was deleted or the disk failed.
                    f.state = FileState::Failed;
                    self.store.save_file(&f)?;
                    self.events.push_back(Event::FileProgress {
                        message: f.message_id,
                        done: f.done,
                        total: f.chunks,
                        state: f.state,
                    });
                    break;
                }
            };
            let inner = Inner::FileChunk {
                id: *fid,
                index: send.next,
                data,
            };
            let packet = self.seal(peer, &inner, now)?;
            self.store
                .add_file_packet(&packet.id, fid, peer, send.next as i64)?;
            send.next += 1;
            self.store.save_file_send(fid, peer, &send)?;
            self.dispatch(peer, &packet, now)?;
        }
        Ok(())
    }

    /// Someone offers us a file.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn on_file_offer(
        &mut self,
        peer: &PublicIdentity,
        packet_id: &[u8; 16],
        id: [u8; 16],
        group: Option<[u8; 16]>,
        name: &str,
        mime: String,
        size: u64,
        hash: [u8; 32],
        thumb: Vec<u8>,
        now: i64,
    ) -> Result<()> {
        if size == 0 || size > MAX_FILE || thumb.len() > MAX_THUMB || mime.len() > MAX_MIME {
            return Ok(());
        }
        if self.store.file(&id)?.is_some() {
            return Ok(());
        }
        if let Some(g) = group {
            match self.store.group(&g)? {
                Some(grp) if grp.members.contains(peer) => {}
                _ => return Ok(()),
            }
        } else {
            let c = self.store.contact(peer)?.expect("added by caller");
            if c.state == ContactState::Hidden {
                self.store.set_contact_state(peer, ContactState::Request)?;
                self.events.push_back(Event::ContactUpdated(*peer));
            }
        }
        let Ok(folder) = self.file_folder(&id) else {
            return Ok(());
        };
        let name = safe_file_name(name);
        let path = folder.join(&name).to_string_lossy().into_owned();
        let part = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(part_path(&path))
            .and_then(|f| f.set_len(size));
        let msg = match group {
            Some(g) => self.store.add_group_message(
                &g,
                peer,
                false,
                b"",
                now,
                MessageStatus::Received,
                Some(packet_id),
            )?,
            None => self.store.add_message(
                peer,
                false,
                b"",
                now,
                MessageStatus::Received,
                Some(packet_id),
            )?,
        };
        self.store.set_message_file(msg, &id)?;
        let chunks = chunk_count(size);
        self.store.save_file(&FileRecord {
            id,
            message_id: msg,
            outgoing: false,
            name,
            mime,
            size,
            chunks,
            hash,
            path,
            thumb: (!thumb.is_empty()).then_some(thumb),
            have: vec![0u8; (chunks as usize).div_ceil(8)],
            done: 0,
            state: if part.is_ok() {
                FileState::Transferring
            } else {
                FileState::Failed
            },
        })?;
        self.push_received(msg)?;
        Ok(())
    }

    /// A piece of a file we were offered.
    pub(crate) fn on_file_chunk(
        &mut self,
        peer: &PublicIdentity,
        id: [u8; 16],
        index: u32,
        data: Vec<u8>,
    ) -> Result<()> {
        let Some(mut f) = self.store.file(&id)? else {
            return Ok(());
        };
        let from_sender = self
            .store
            .message(f.message_id)?
            .is_some_and(|m| m.peer == *peer);
        if f.outgoing || !from_sender || index >= f.chunks {
            return Ok(());
        }
        let start = index as u64 * FILE_CHUNK as u64;
        let expected = (f.size - start).min(FILE_CHUNK as u64) as usize;
        if data.len() != expected || f.state != FileState::Transferring {
            return Ok(());
        }
        let (byte, bit) = (index as usize / 8, 1u8 << (index % 8));
        if f.have.get(byte).is_some_and(|b| b & bit != 0) {
            return Ok(());
        }
        let part = part_path(&f.path);
        let written = OpenOptions::new()
            .write(true)
            .open(&part)
            .and_then(|mut file| {
                file.seek(SeekFrom::Start(start))?;
                file.write_all(&data)
            });
        if written.is_err() {
            f.state = FileState::Failed;
        } else {
            if let Some(b) = f.have.get_mut(byte) {
                *b |= bit;
            }
            f.done += 1;
            if f.done >= f.chunks {
                let ok = hash_file(&part).is_ok_and(|h| h == f.hash)
                    && fs::rename(&part, &f.path).is_ok();
                f.state = if ok {
                    FileState::Complete
                } else {
                    let _ = fs::remove_file(&part);
                    FileState::Failed
                };
            }
        }
        self.store.save_file(&f)?;
        self.events.push_back(Event::FileProgress {
            message: f.message_id,
            done: f.done,
            total: f.chunks,
            state: f.state,
        });
        Ok(())
    }

    /// Delete files on disk whose chat or group was removed.
    pub(crate) fn clean_files(&mut self) -> Result<()> {
        for path in self.store.take_orphan_files()? {
            let p = PathBuf::from(&path);
            let _ = fs::remove_file(part_path(&path));
            let _ = fs::remove_file(&p);
            if let Some(dir) = p.parent() {
                let _ = fs::remove_dir(dir);
            }
        }
        Ok(())
    }

    /// Forget a contact, their chat and its files.
    pub fn remove_contact(&mut self, who: &PublicIdentity) -> Result<()> {
        self.store.remove_contact(who)?;
        self.clean_files()
    }
}
