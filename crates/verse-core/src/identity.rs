//! User identity: one 32-byte master seed from which both the signing key
//! (Ed25519) and the key-agreement key (X25519) are derived.
//!
//! The seed is the only secret a user has to back up. There is no account,
//! phone number or server: the public identity *is* the address.

use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use hkdf::Hkdf;
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use x25519_dalek::{PublicKey as DhPublic, StaticSecret};
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::Error;

const KDF_SALT: &[u8] = b"verse/identity/v1";
const INFO_SIGN: &[u8] = b"ed25519";
const INFO_DH: &[u8] = b"x25519";
const FINGERPRINT_DOMAIN: &[u8] = b"verse/fingerprint/v1";
const MAILBOX_DOMAIN: &[u8] = b"verse/mailbox/v1";
/// Milliseconds in one mailbox period.
pub const MAILBOX_PERIOD_MS: i64 = 86_400_000;

/// Secret master seed. Wiped from memory on drop.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct Seed([u8; 32]);

impl Seed {
    pub fn generate() -> Self {
        let mut bytes = [0u8; 32];
        OsRng.fill_bytes(&mut bytes);
        Seed(bytes)
    }

    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Seed(bytes)
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    fn derive(&self, info: &[u8]) -> [u8; 32] {
        let hk = Hkdf::<Sha256>::new(Some(KDF_SALT), &self.0);
        let mut out = [0u8; 32];
        hk.expand(info, &mut out)
            .expect("32 bytes is a valid HKDF-SHA256 output length");
        out
    }
}

/// A user's full (secret) identity.
pub struct Identity {
    seed: Seed,
    signing: SigningKey,
    dh: StaticSecret,
}

impl Identity {
    pub fn generate() -> Self {
        Self::from_seed(Seed::generate())
    }

    pub fn from_seed(seed: Seed) -> Self {
        let mut sign_bytes = seed.derive(INFO_SIGN);
        let mut dh_bytes = seed.derive(INFO_DH);
        let signing = SigningKey::from_bytes(&sign_bytes);
        let dh = StaticSecret::from(dh_bytes);
        sign_bytes.zeroize();
        dh_bytes.zeroize();
        Identity { seed, signing, dh }
    }

    pub fn seed(&self) -> &Seed {
        &self.seed
    }

    pub fn public(&self) -> PublicIdentity {
        PublicIdentity {
            sign: self.signing.verifying_key().to_bytes(),
            dh: DhPublic::from(&self.dh).to_bytes(),
        }
    }

    pub fn sign(&self, msg: &[u8]) -> [u8; 64] {
        self.signing.sign(msg).to_bytes()
    }

    /// Raw X25519 secret, for handing to the Noise implementation.
    pub(crate) fn dh_secret_bytes(&self) -> [u8; 32] {
        self.dh.to_bytes()
    }
}

/// The public half of an identity: what goes into a QR code or invite.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PublicIdentity {
    pub sign: [u8; 32],
    pub dh: [u8; 32],
}

impl PublicIdentity {
    pub fn verify(&self, msg: &[u8], sig: &[u8; 64]) -> Result<(), Error> {
        let vk = VerifyingKey::from_bytes(&self.sign).map_err(|_| Error::BadKey)?;
        vk.verify(msg, &Signature::from_bytes(sig))
            .map_err(|_| Error::BadSignature)
    }

    /// Stable 32-byte fingerprint of the identity.
    pub fn fingerprint(&self) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(FINGERPRINT_DOMAIN);
        h.update(self.sign);
        h.update(self.dh);
        h.finalize().into()
    }

    /// Recipient tag put in packet headers instead of the identity itself.
    /// It changes every day (`day` = Unix time in days), so a passer-by who
    /// does not already know this person cannot follow their mail around.
    pub fn mailbox(&self, day: u64) -> [u8; 16] {
        let mut h = Sha256::new();
        h.update(MAILBOX_DOMAIN);
        h.update(self.fingerprint());
        h.update(day.to_be_bytes());
        let d: [u8; 32] = h.finalize().into();
        let mut out = [0u8; 16];
        out.copy_from_slice(&d[..16]);
        out
    }

    /// Short id used in logs and lookups (first 16 bytes of the fingerprint).
    pub fn short_id(&self) -> [u8; 16] {
        let fp = self.fingerprint();
        let mut id = [0u8; 16];
        id.copy_from_slice(&fp[..16]);
        id
    }
}

/// Safety number shown to two users so they can compare it in person.
/// Same for both sides regardless of order: 12 groups of 5 digits.
pub fn safety_number(a: &PublicIdentity, b: &PublicIdentity) -> String {
    let (fa, fb) = (a.fingerprint(), b.fingerprint());
    let (lo, hi) = if fa <= fb { (fa, fb) } else { (fb, fa) };
    let mut h = Sha256::new();
    h.update(b"verse/safety-number/v1");
    h.update(lo);
    h.update(hi);
    let digest: [u8; 32] = h.finalize().into();
    let mut groups = Vec::with_capacity(12);
    for chunk in digest.chunks(2).take(12) {
        // 16 bits -> 0..65535, reduce to 5 digits.
        let v = u32::from(u16::from_be_bytes([chunk[0], chunk[1]])) % 100_000;
        groups.push(format!("{v:05}"));
    }
    groups.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_seed_same_identity() {
        let seed = Seed::from_bytes([7u8; 32]);
        let a = Identity::from_seed(seed.clone());
        let b = Identity::from_seed(seed);
        assert_eq!(a.public(), b.public());
    }

    #[test]
    fn different_seeds_differ() {
        assert_ne!(Identity::generate().public(), Identity::generate().public());
    }

    #[test]
    fn sign_and_verify() {
        let id = Identity::generate();
        let sig = id.sign(b"hello");
        assert!(id.public().verify(b"hello", &sig).is_ok());
        assert!(id.public().verify(b"hellO", &sig).is_err());
    }

    #[test]
    fn mailbox_changes_daily() {
        let p = Identity::generate().public();
        assert_eq!(p.mailbox(5), p.mailbox(5));
        assert_ne!(p.mailbox(5), p.mailbox(6));
        assert_ne!(p.mailbox(5), Identity::generate().public().mailbox(5));
    }

    #[test]
    fn safety_number_is_symmetric() {
        let a = Identity::generate().public();
        let b = Identity::generate().public();
        let n = safety_number(&a, &b);
        assert_eq!(n, safety_number(&b, &a));
        assert_eq!(n.split(' ').count(), 12);
    }
}
