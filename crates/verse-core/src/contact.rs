//! Contact card: what one person shows the other as a QR code (or sends as
//! a link) to become contacts. It carries the public identity, a display
//! name and a signed prekey, so the new contact can write right away, even
//! while the owner is offline.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde::{Deserialize, Serialize};

use crate::identity::{Identity, PublicIdentity};
use crate::ratchet::{PrekeyBundle, SignedPrekey};
use crate::Error;

const CARD_DOMAIN: &[u8] = b"verse/card/v1";
/// Text prefix, so a scanner can tell a Verse QR code from any other.
pub const CARD_PREFIX: &str = "VERSE1:";
/// Longest display name, in bytes of UTF-8.
pub const MAX_NAME_LEN: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactCard {
    pub name: String,
    pub bundle: PrekeyBundle,
    #[serde(with = "crate::sig_bytes")]
    sig: [u8; 64],
}

fn signed_part(name: &str, bundle: &PrekeyBundle) -> Result<Vec<u8>, Error> {
    let body = postcard::to_allocvec(&(name, bundle)).map_err(|_| Error::Malformed)?;
    Ok([CARD_DOMAIN, &body].concat())
}

impl ContactCard {
    pub fn new(owner: &Identity, name: &str, prekey: &SignedPrekey) -> Result<Self, Error> {
        let name = clean_name(name)?;
        let bundle = prekey.bundle(owner);
        let sig = owner.sign(&signed_part(&name, &bundle)?);
        Ok(ContactCard { name, bundle, sig })
    }

    pub fn identity(&self) -> &PublicIdentity {
        &self.bundle.identity
    }

    /// Checks both the card signature and the prekey signature.
    pub fn verify(&self) -> Result<(), Error> {
        self.bundle.verify()?;
        self.bundle
            .identity
            .verify(&signed_part(&self.name, &self.bundle)?, &self.sig)
    }

    /// Text for a QR code or an invite link.
    pub fn to_text(&self) -> Result<String, Error> {
        let bytes = postcard::to_allocvec(self).map_err(|_| Error::Malformed)?;
        Ok(format!("{CARD_PREFIX}{}", URL_SAFE_NO_PAD.encode(bytes)))
    }

    /// Parse and verify a scanned card.
    pub fn from_text(text: &str) -> Result<Self, Error> {
        let b64 = text
            .trim()
            .strip_prefix(CARD_PREFIX)
            .ok_or(Error::Malformed)?;
        if b64.len() > 1024 {
            return Err(Error::TooLarge);
        }
        let bytes = URL_SAFE_NO_PAD.decode(b64).map_err(|_| Error::Malformed)?;
        let card: ContactCard = postcard::from_bytes(&bytes).map_err(|_| Error::Malformed)?;
        clean_name(&card.name)?;
        card.verify()?;
        Ok(card)
    }
}

/// Trim a display name and check it is 1..=64 bytes with no control characters.
pub fn clean_name(name: &str) -> Result<String, Error> {
    let name = name.trim();
    if name.is_empty() || name.len() > MAX_NAME_LEN || name.chars().any(char::is_control) {
        return Err(Error::Malformed);
    }
    Ok(name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_through_text() {
        let me = Identity::generate();
        let card = ContactCard::new(&me, "  Миша ", &SignedPrekey::generate(3)).unwrap();
        let text = card.to_text().unwrap();
        assert!(text.starts_with(CARD_PREFIX));
        assert!(
            text.len() < 400,
            "fits comfortably in a QR code: {}",
            text.len()
        );
        let back = ContactCard::from_text(&text).unwrap();
        assert_eq!(back, card);
        assert_eq!(back.name, "Миша");
        assert_eq!(back.identity(), &me.public());
    }

    #[test]
    fn tampered_name_rejected() {
        let me = Identity::generate();
        let mut card = ContactCard::new(&me, "Misha", &SignedPrekey::generate(1)).unwrap();
        card.name = "Mallory".into();
        assert!(ContactCard::from_text(&card.to_text().unwrap()).is_err());
    }

    #[test]
    fn bad_input_rejected() {
        assert!(ContactCard::from_text("hello").is_err());
        assert!(ContactCard::from_text("VERSE1:!!!").is_err());
        let me = Identity::generate();
        assert!(ContactCard::new(&me, "", &SignedPrekey::generate(1)).is_err());
        assert!(ContactCard::new(&me, "a\nb", &SignedPrekey::generate(1)).is_err());
    }
}
