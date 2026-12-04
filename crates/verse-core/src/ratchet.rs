//! End-to-end encryption for messages to a contact who may be offline.
//!
//! The Noise session in [`crate::session`] needs both phones online at the
//! same time. Mesh and relay delivery is store-and-forward: the message sits
//! on other nodes until the recipient shows up. For that we use the Signal
//! design:
//!
//! * **X3DH start.** Every user publishes, inside their contact card, a
//!   [`PrekeyBundle`]: a medium-term X25519 key signed by their identity. A
//!   sender can derive a shared secret from it without any reply.
//!   (There is no server, so there are no one-time prekeys.)
//! * **Double Ratchet.** Every message gets a fresh key, and every reply turns
//!   the Diffie–Hellman ratchet. A stolen phone does not reveal old messages
//!   (forward secrecy), and the session heals after a key leak.
//!
//! Plaintext is padded to fixed buckets before encryption, like everything
//! else in Verse. Headers are not encrypted yet; they only carry a ratchet
//! public key and two counters.

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use x25519_dalek::{PublicKey, StaticSecret};
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::identity::{Identity, PublicIdentity};
use crate::packet::{pad, unpad};
use crate::Error;

const PREKEY_DOMAIN: &[u8] = b"verse/prekey/v1";
const X3DH_INFO: &[u8] = b"verse/x3dh/v1";
const RK_INFO: &[u8] = b"verse/ratchet/root/v1";
const AD_DOMAIN: &[u8] = b"verse/ratchet/ad/v1";
/// Most message keys we derive ahead in one chain (lost or reordered mail).
pub const MAX_SKIP: u32 = 1000;
/// Most skipped keys kept in total; the oldest are dropped first.
pub const MAX_SKIPPED_TOTAL: usize = 2000;

fn dh(secret: &[u8; 32], public: &[u8; 32]) -> Result<[u8; 32], Error> {
    let shared = StaticSecret::from(*secret).diffie_hellman(&PublicKey::from(*public));
    // Reject low-order points: they would make the shared secret predictable.
    if !shared.was_contributory() {
        return Err(Error::BadKey);
    }
    Ok(shared.to_bytes())
}

fn new_secret() -> [u8; 32] {
    let mut b = [0u8; 32];
    OsRng.fill_bytes(&mut b);
    b
}

fn public_of(secret: &[u8; 32]) -> [u8; 32] {
    PublicKey::from(&StaticSecret::from(*secret)).to_bytes()
}

/// Root-key step: returns (new root key, new chain key).
fn kdf_rk(rk: &[u8; 32], dh_out: &[u8; 32]) -> ([u8; 32], [u8; 32]) {
    let hk = Hkdf::<Sha256>::new(Some(rk), dh_out);
    let mut out = [0u8; 64];
    hk.expand(RK_INFO, &mut out).expect("64 bytes is valid");
    let mut a = [0u8; 32];
    let mut b = [0u8; 32];
    a.copy_from_slice(&out[..32]);
    b.copy_from_slice(&out[32..]);
    out.zeroize();
    (a, b)
}

/// Chain-key step: returns (next chain key, message key).
fn kdf_ck(ck: &[u8; 32]) -> ([u8; 32], [u8; 32]) {
    let step = |byte: u8| -> [u8; 32] {
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(ck).expect("any key size");
        mac.update(&[byte]);
        mac.finalize().into_bytes().into()
    };
    (step(2), step(1))
}

// Every message key is used exactly once, so a fixed nonce is safe.
fn seal(mk: &[u8; 32], plaintext: &[u8], ad: &[u8]) -> Vec<u8> {
    ChaCha20Poly1305::new(Key::from_slice(mk))
        .encrypt(
            Nonce::from_slice(&[0u8; 12]),
            Payload {
                msg: plaintext,
                aad: ad,
            },
        )
        .expect("encryption cannot fail for in-memory buffers")
}

fn open(mk: &[u8; 32], ciphertext: &[u8], ad: &[u8]) -> Result<Vec<u8>, Error> {
    ChaCha20Poly1305::new(Key::from_slice(mk))
        .decrypt(
            Nonce::from_slice(&[0u8; 12]),
            Payload {
                msg: ciphertext,
                aad: ad,
            },
        )
        .map_err(|_| Error::Decrypt)
}

/// Secret half of a signed prekey. Rotate it every few weeks; keep old ones
/// around for a while so mail sent to them can still be read.
#[derive(Clone, Zeroize, ZeroizeOnDrop, Serialize, Deserialize)]
pub struct SignedPrekey {
    #[zeroize(skip)]
    id: u32,
    secret: [u8; 32],
}

impl SignedPrekey {
    pub fn generate(id: u32) -> Self {
        SignedPrekey {
            id,
            secret: new_secret(),
        }
    }

    pub fn id(&self) -> u32 {
        self.id
    }

    pub fn public(&self) -> [u8; 32] {
        public_of(&self.secret)
    }

    /// The public bundle to put in this user's contact card.
    pub fn bundle(&self, owner: &Identity) -> PrekeyBundle {
        let prekey = self.public();
        PrekeyBundle {
            identity: owner.public(),
            prekey_id: self.id,
            prekey,
            sig: owner.sign(&prekey_message(self.id, &prekey)),
        }
    }
}

fn prekey_message(id: u32, prekey: &[u8; 32]) -> Vec<u8> {
    [PREKEY_DOMAIN, &id.to_be_bytes(), prekey].concat()
}

/// What a contact publishes so others can write to them while they are away.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrekeyBundle {
    pub identity: PublicIdentity,
    pub prekey_id: u32,
    pub prekey: [u8; 32],
    #[serde(with = "crate::sig_bytes")]
    pub sig: [u8; 64],
}

impl PrekeyBundle {
    pub fn verify(&self) -> Result<(), Error> {
        self.identity
            .verify(&prekey_message(self.prekey_id, &self.prekey), &self.sig)
    }
}

/// Sent with every message until the recipient answers, so they can set up
/// the session from whichever message reaches them first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InitInfo {
    pub sender: PublicIdentity,
    pub ephemeral: [u8; 32],
    pub prekey_id: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Header {
    /// Sender's current ratchet public key.
    pub dh: [u8; 32],
    /// Length of the sender's previous sending chain.
    pub pn: u32,
    /// Message number in the current chain.
    pub n: u32,
}

/// One encrypted message; this goes into a [`crate::Packet`] body.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Envelope {
    pub init: Option<InitInfo>,
    pub header: Header,
    pub ciphertext: Vec<u8>,
}

impl Envelope {
    pub fn encode(&self) -> Result<Vec<u8>, Error> {
        postcard::to_allocvec(self).map_err(|_| Error::Malformed)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        postcard::from_bytes(bytes).map_err(|_| Error::Malformed)
    }

    fn aad(&self, session_ad: &[u8]) -> Result<Vec<u8>, Error> {
        let mut ad = session_ad.to_vec();
        let h = postcard::to_allocvec(&(&self.init, &self.header)).map_err(|_| Error::Malformed)?;
        ad.extend_from_slice(&h);
        Ok(ad)
    }
}

#[derive(Clone, Zeroize, ZeroizeOnDrop, Serialize, Deserialize)]
struct SkippedKey {
    dh: [u8; 32],
    n: u32,
    mk: [u8; 32],
}

/// Double Ratchet session with one contact. Save it (with [`Ratchet::to_bytes`])
/// after every encrypt/decrypt: reusing an old state breaks security.
#[derive(Clone, Zeroize, ZeroizeOnDrop, Serialize, Deserialize)]
pub struct Ratchet {
    #[zeroize(skip)]
    peer: PublicIdentity,
    ad: Vec<u8>,
    dhs: [u8; 32],
    dhr: Option<[u8; 32]>,
    rk: [u8; 32],
    cks: Option<[u8; 32]>,
    ckr: Option<[u8; 32]>,
    ns: u32,
    nr: u32,
    pn: u32,
    skipped: Vec<SkippedKey>,
    #[zeroize(skip)]
    pending_init: Option<InitInfo>,
}

/// Binds the session to both identities, initiator first.
fn session_ad(initiator: &PublicIdentity, responder: &PublicIdentity) -> Vec<u8> {
    [
        AD_DOMAIN,
        &initiator.fingerprint(),
        &responder.fingerprint(),
    ]
    .concat()
}

fn x3dh_secret(parts: [[u8; 32]; 3]) -> [u8; 32] {
    let mut ikm = Vec::with_capacity(128);
    ikm.extend_from_slice(&[0xFF; 32]);
    for p in &parts {
        ikm.extend_from_slice(p);
    }
    let hk = Hkdf::<Sha256>::new(Some(&[0u8; 32]), &ikm);
    let mut sk = [0u8; 32];
    hk.expand(X3DH_INFO, &mut sk).expect("32 bytes is valid");
    ikm.zeroize();
    sk
}

impl Ratchet {
    /// Start a session with a contact from their published bundle. Works
    /// while they are offline: the first message carries everything needed.
    pub fn initiate(me: &Identity, bundle: &PrekeyBundle) -> Result<Self, Error> {
        bundle.verify()?;
        let ik = me.dh_secret_bytes();
        let ek = new_secret();
        let sk = x3dh_secret([
            dh(&ik, &bundle.prekey)?,
            dh(&ek, &bundle.identity.dh)?,
            dh(&ek, &bundle.prekey)?,
        ]);
        let dhs = new_secret();
        let (rk, cks) = kdf_rk(&sk, &dh(&dhs, &bundle.prekey)?);
        Ok(Ratchet {
            peer: bundle.identity,
            ad: session_ad(&me.public(), &bundle.identity),
            dhs,
            dhr: Some(bundle.prekey),
            rk,
            cks: Some(cks),
            ckr: None,
            ns: 0,
            nr: 0,
            pn: 0,
            skipped: Vec::new(),
            pending_init: Some(InitInfo {
                sender: me.public(),
                ephemeral: public_of(&ek),
                prekey_id: bundle.prekey_id,
            }),
        })
    }

    /// Set up the session on the receiving side from the first message that
    /// arrives. `prekey` must be the one named by `envelope.init.prekey_id`.
    /// Returns the session and the decrypted first message.
    pub fn accept(
        me: &Identity,
        prekey: &SignedPrekey,
        envelope: &Envelope,
    ) -> Result<(Self, Vec<u8>), Error> {
        let init = envelope.init.ok_or(Error::NotInitMessage)?;
        if init.prekey_id != prekey.id {
            return Err(Error::NotInitMessage);
        }
        let ik = me.dh_secret_bytes();
        let sk = x3dh_secret([
            dh(&prekey.secret, &init.sender.dh)?,
            dh(&ik, &init.ephemeral)?,
            dh(&prekey.secret, &init.ephemeral)?,
        ]);
        let mut r = Ratchet {
            peer: init.sender,
            ad: session_ad(&init.sender, &me.public()),
            dhs: prekey.secret,
            dhr: None,
            rk: sk,
            cks: None,
            ckr: None,
            ns: 0,
            nr: 0,
            pn: 0,
            skipped: Vec::new(),
            pending_init: None,
        };
        let plaintext = r.decrypt(envelope)?;
        Ok((r, plaintext))
    }

    pub fn peer(&self) -> &PublicIdentity {
        &self.peer
    }

    pub fn encrypt(&mut self, plaintext: &[u8]) -> Result<Envelope, Error> {
        let cks = self.cks.ok_or(Error::HandshakeIncomplete)?;
        let (next, mut mk) = kdf_ck(&cks);
        let mut env = Envelope {
            init: self.pending_init,
            header: Header {
                dh: public_of(&self.dhs),
                pn: self.pn,
                n: self.ns,
            },
            ciphertext: Vec::new(),
        };
        let mut padded = pad(plaintext)?;
        env.ciphertext = seal(&mk, &padded, &env.aad(&self.ad)?);
        padded.zeroize();
        mk.zeroize();
        self.cks = Some(next);
        self.ns += 1;
        Ok(env)
    }

    /// Decrypt a message. On any error the session is left unchanged, so a
    /// forged or corrupted packet cannot break it.
    pub fn decrypt(&mut self, env: &Envelope) -> Result<Vec<u8>, Error> {
        let mut next = self.clone();
        let out = next.decrypt_inner(env)?;
        *self = next;
        Ok(out)
    }

    fn decrypt_inner(&mut self, env: &Envelope) -> Result<Vec<u8>, Error> {
        let ad = env.aad(&self.ad)?;
        let h = env.header;
        if let Some(i) = self.skipped.iter().position(|s| s.dh == h.dh && s.n == h.n) {
            let s = self.skipped.remove(i);
            return unpad(&open(&s.mk, &env.ciphertext, &ad)?);
        }
        if self.dhr != Some(h.dh) {
            self.skip_until(h.pn)?;
            self.dh_ratchet(&h.dh)?;
        }
        self.skip_until(h.n)?;
        let ckr = self.ckr.ok_or(Error::Decrypt)?;
        let (next, mut mk) = kdf_ck(&ckr);
        let padded = open(&mk, &env.ciphertext, &ad);
        mk.zeroize();
        let plaintext = unpad(&padded?)?;
        self.ckr = Some(next);
        self.nr += 1;
        // The peer has our reply chain now; stop re-sending the init data.
        self.pending_init = None;
        Ok(plaintext)
    }

    fn skip_until(&mut self, until: u32) -> Result<(), Error> {
        let (Some(mut ckr), Some(dhr)) = (self.ckr, self.dhr) else {
            return Ok(());
        };
        if until < self.nr {
            return Ok(());
        }
        if until - self.nr > MAX_SKIP {
            return Err(Error::TooManySkipped);
        }
        while self.nr < until {
            let (next, mk) = kdf_ck(&ckr);
            self.skipped.push(SkippedKey {
                dh: dhr,
                n: self.nr,
                mk,
            });
            ckr = next;
            self.nr += 1;
        }
        self.ckr = Some(ckr);
        if self.skipped.len() > MAX_SKIPPED_TOTAL {
            let extra = self.skipped.len() - MAX_SKIPPED_TOTAL;
            self.skipped.drain(..extra);
        }
        Ok(())
    }

    fn dh_ratchet(&mut self, their: &[u8; 32]) -> Result<(), Error> {
        self.pn = self.ns;
        self.ns = 0;
        self.nr = 0;
        self.dhr = Some(*their);
        let (rk, ckr) = kdf_rk(&self.rk, &dh(&self.dhs, their)?);
        self.dhs = new_secret();
        let (rk, cks) = kdf_rk(&rk, &dh(&self.dhs, their)?);
        self.rk = rk;
        self.ckr = Some(ckr);
        self.cks = Some(cks);
        Ok(())
    }

    /// Serialize for the encrypted store.
    pub fn to_bytes(&self) -> Result<Vec<u8>, Error> {
        postcard::to_allocvec(self).map_err(|_| Error::Malformed)
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, Error> {
        postcard::from_bytes(bytes).map_err(|_| Error::Malformed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Pair {
        alice: Ratchet,
        bob: Ratchet,
    }

    fn start(first: &[u8]) -> Pair {
        let alice_id = Identity::generate();
        let bob_id = Identity::generate();
        let prekey = SignedPrekey::generate(1);
        let mut alice = Ratchet::initiate(&alice_id, &prekey.bundle(&bob_id)).unwrap();
        let env = alice.encrypt(first).unwrap();
        let (bob, got) = Ratchet::accept(&bob_id, &prekey, &env).unwrap();
        assert_eq!(got, first);
        assert_eq!(bob.peer(), &alice_id.public());
        Pair { alice, bob }
    }

    #[test]
    fn offline_first_message_and_replies() {
        let mut p = start(b"privet, ty offline?");
        for i in 0..5 {
            let m = format!("bob {i}");
            let e = p.bob.encrypt(m.as_bytes()).unwrap();
            assert_eq!(p.alice.decrypt(&e).unwrap(), m.as_bytes());
            let m = format!("alice {i}");
            let e = p.alice.encrypt(m.as_bytes()).unwrap();
            assert!(e.init.is_none(), "init data stops after a reply");
            assert_eq!(p.bob.decrypt(&e).unwrap(), m.as_bytes());
        }
    }

    #[test]
    fn several_messages_before_any_reply() {
        let alice_id = Identity::generate();
        let bob_id = Identity::generate();
        let prekey = SignedPrekey::generate(7);
        let mut alice = Ratchet::initiate(&alice_id, &prekey.bundle(&bob_id)).unwrap();
        let e1 = alice.encrypt(b"1").unwrap();
        let e2 = alice.encrypt(b"2").unwrap();
        let e3 = alice.encrypt(b"3").unwrap();
        // The second message happens to arrive first.
        let (mut bob, got) = Ratchet::accept(&bob_id, &prekey, &e2).unwrap();
        assert_eq!(got, b"2");
        assert_eq!(bob.decrypt(&e3).unwrap(), b"3");
        assert_eq!(bob.decrypt(&e1).unwrap(), b"1");
    }

    #[test]
    fn out_of_order_across_ratchet_steps() {
        let mut p = start(b"hi");
        let a1 = p.bob.encrypt(b"b1").unwrap();
        let a2 = p.bob.encrypt(b"b2").unwrap();
        assert_eq!(p.alice.decrypt(&a2).unwrap(), b"b2");
        let r = p.alice.encrypt(b"a").unwrap();
        assert_eq!(p.bob.decrypt(&r).unwrap(), b"a");
        let a3 = p.bob.encrypt(b"b3").unwrap();
        assert_eq!(p.alice.decrypt(&a3).unwrap(), b"b3");
        assert_eq!(p.alice.decrypt(&a1).unwrap(), b"b1");
    }

    #[test]
    fn replay_and_tamper_rejected_without_damage() {
        let mut p = start(b"hi");
        let e = p.alice.encrypt(b"once").unwrap();
        assert_eq!(p.bob.decrypt(&e).unwrap(), b"once");
        assert_eq!(p.bob.decrypt(&e), Err(Error::Decrypt));

        let mut bad = p.alice.encrypt(b"x").unwrap();
        let good = bad.clone();
        bad.ciphertext[0] ^= 1;
        assert_eq!(p.bob.decrypt(&bad), Err(Error::Decrypt));
        let mut bad_header = good.clone();
        bad_header.header.n += 1;
        assert!(p.bob.decrypt(&bad_header).is_err());
        // Session still works after the forgeries.
        assert_eq!(p.bob.decrypt(&good).unwrap(), b"x");
    }

    #[test]
    fn huge_gap_is_refused() {
        let mut p = start(b"hi");
        let mut e = p.alice.encrypt(b"x").unwrap();
        e.header.n = MAX_SKIP + 10;
        assert_eq!(p.bob.decrypt(&e), Err(Error::TooManySkipped));
    }

    #[test]
    fn forged_bundle_rejected() {
        let alice = Identity::generate();
        let bob = Identity::generate();
        let mallory = Identity::generate();
        let mut bundle = SignedPrekey::generate(1).bundle(&bob);
        bundle.prekey = SignedPrekey::generate(1).bundle(&mallory).prekey;
        assert!(Ratchet::initiate(&alice, &bundle).is_err());
    }

    #[test]
    fn wrong_recipient_cannot_read() {
        let alice = Identity::generate();
        let bob = Identity::generate();
        let eve = Identity::generate();
        let prekey = SignedPrekey::generate(1);
        let mut a = Ratchet::initiate(&alice, &prekey.bundle(&bob)).unwrap();
        let e = a.encrypt(b"for bob").unwrap();
        assert!(Ratchet::accept(&eve, &prekey, &e).is_err());
    }

    #[test]
    fn state_survives_serialization() {
        let mut p = start(b"hi");
        let saved = p.bob.to_bytes().unwrap();
        let mut bob = Ratchet::from_bytes(&saved).unwrap();
        let e = p.alice.encrypt(b"after restart").unwrap();
        assert_eq!(bob.decrypt(&e).unwrap(), b"after restart");
        let env = Envelope::decode(&p.bob.encrypt(b"r").unwrap().encode().unwrap()).unwrap();
        assert_eq!(p.alice.decrypt(&env).unwrap(), b"r");
    }
}
