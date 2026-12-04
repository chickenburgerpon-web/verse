//! Encrypted link between two Verse nodes, using the Noise XX pattern.
//!
//! Noise authenticates the X25519 keys. On top of that each side sends, inside
//! the encrypted handshake, its Ed25519 key and a signature over its X25519
//! key. That binds the link to the full Verse identity, so a relay or a
//! neighbour on the mesh cannot impersonate anyone.

use serde::{Deserialize, Serialize};
use snow::{Builder, HandshakeState, TransportState};

use crate::identity::{Identity, PublicIdentity};
use crate::Error;

pub const NOISE_PARAMS: &str = "Noise_XX_25519_ChaChaPoly_BLAKE2s";
/// Prologue mixed into the handshake: peers on another protocol version fail.
const PROLOGUE: &[u8] = b"verse/noise/v1";
const BINDING_DOMAIN: &[u8] = b"verse/noise-binding/v1";
/// Largest Noise message; plaintext must leave room for the 16-byte tag.
pub const MAX_MESSAGE: usize = 65535;
const TAG_LEN: usize = 16;

#[derive(Serialize, Deserialize)]
struct IdentityProof {
    sign: [u8; 32],
    #[serde(with = "sig_bytes")]
    sig: [u8; 64],
}

mod sig_bytes {
    use serde::{de::Error, Deserialize, Deserializer, Serializer};
    pub fn serialize<S: Serializer>(v: &[u8; 64], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_bytes(v)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<[u8; 64], D::Error> {
        let v: &[u8] = Deserialize::deserialize(d)?;
        v.try_into().map_err(|_| D::Error::custom("signature must be 64 bytes"))
    }
}

fn binding_message(dh: &[u8; 32]) -> Vec<u8> {
    [BINDING_DOMAIN, dh.as_slice()].concat()
}

fn proof_for(identity: &Identity) -> Result<Vec<u8>, Error> {
    let public = identity.public();
    let proof = IdentityProof {
        sign: public.sign,
        sig: identity.sign(&binding_message(&public.dh)),
    };
    postcard::to_allocvec(&proof).map_err(|_| Error::Malformed)
}

fn check_proof(payload: &[u8], remote_dh: &[u8]) -> Result<PublicIdentity, Error> {
    let proof: IdentityProof = postcard::from_bytes(payload).map_err(|_| Error::Malformed)?;
    let dh: [u8; 32] = remote_dh.try_into().map_err(|_| Error::BadKey)?;
    let peer = PublicIdentity { sign: proof.sign, dh };
    peer.verify(&binding_message(&dh), &proof.sig)?;
    Ok(peer)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Role {
    Initiator,
    Responder,
}

/// Handshake in progress. Messages go: initiator -> responder -> initiator.
pub struct Handshake {
    state: HandshakeState,
    role: Role,
    proof: Vec<u8>,
    step: u8,
    peer: Option<PublicIdentity>,
    expected: Option<PublicIdentity>,
}

impl Handshake {
    /// `expected` pins the peer we mean to reach (e.g. a known contact);
    /// the handshake fails if someone else answers.
    pub fn initiator(me: &Identity, expected: Option<PublicIdentity>) -> Result<Self, Error> {
        Self::new(me, Role::Initiator, expected)
    }

    pub fn responder(me: &Identity) -> Result<Self, Error> {
        Self::new(me, Role::Responder, None)
    }

    fn new(me: &Identity, role: Role, expected: Option<PublicIdentity>) -> Result<Self, Error> {
        let secret = me.dh_secret_bytes();
        let builder = Builder::new(NOISE_PARAMS.parse().map_err(|_| Error::Noise)?)
            .local_private_key(&secret)
            .prologue(PROLOGUE);
        let state = match role {
            Role::Initiator => builder.build_initiator(),
            Role::Responder => builder.build_responder(),
        }
        .map_err(|_| Error::Noise)?;
        Ok(Handshake {
            state,
            role,
            proof: proof_for(me)?,
            step: 0,
            peer: None,
            expected,
        })
    }

    /// True when it is our turn to send a handshake message.
    pub fn is_my_turn(&self) -> bool {
        self.state.is_my_turn()
    }

    pub fn is_finished(&self) -> bool {
        self.state.is_handshake_finished()
    }

    /// Produce the next handshake message to send.
    pub fn write(&mut self) -> Result<Vec<u8>, Error> {
        // XX: msg 1 (-> e) carries no identity; msgs 2 and 3 are encrypted
        // and carry each side's identity proof.
        let payload: &[u8] = if self.step == 0 { &[] } else { &self.proof };
        let mut buf = vec![0u8; MAX_MESSAGE];
        let n = self
            .state
            .write_message(payload, &mut buf)
            .map_err(|_| Error::Noise)?;
        buf.truncate(n);
        self.step += 1;
        Ok(buf)
    }

    /// Consume a handshake message from the peer.
    pub fn read(&mut self, msg: &[u8]) -> Result<(), Error> {
        let mut buf = vec![0u8; MAX_MESSAGE];
        let n = self
            .state
            .read_message(msg, &mut buf)
            .map_err(|_| Error::Noise)?;
        let carries_proof = match self.role {
            Role::Initiator => self.step == 1,
            Role::Responder => self.step == 2,
        };
        if carries_proof {
            let remote = self.state.get_remote_static().ok_or(Error::Noise)?;
            let peer = check_proof(&buf[..n], remote)?;
            if let Some(expected) = self.expected {
                if expected != peer {
                    return Err(Error::UnexpectedPeer);
                }
            }
            self.peer = Some(peer);
        }
        self.step += 1;
        Ok(())
    }

    /// Finish the handshake and get a session for application data.
    pub fn into_session(self) -> Result<Session, Error> {
        if !self.state.is_handshake_finished() {
            return Err(Error::HandshakeIncomplete);
        }
        let peer = self.peer.ok_or(Error::HandshakeIncomplete)?;
        let transport = self.state.into_transport_mode().map_err(|_| Error::Noise)?;
        Ok(Session { transport, peer })
    }
}

/// Established encrypted session with an authenticated peer.
pub struct Session {
    transport: TransportState,
    peer: PublicIdentity,
}

impl Session {
    pub fn peer(&self) -> &PublicIdentity {
        &self.peer
    }

    pub fn encrypt(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, Error> {
        if plaintext.len() + TAG_LEN > MAX_MESSAGE {
            return Err(Error::TooLarge);
        }
        let mut buf = vec![0u8; plaintext.len() + TAG_LEN];
        let n = self
            .transport
            .write_message(plaintext, &mut buf)
            .map_err(|_| Error::Noise)?;
        buf.truncate(n);
        Ok(buf)
    }

    pub fn decrypt(&mut self, ciphertext: &[u8]) -> Result<Vec<u8>, Error> {
        let mut buf = vec![0u8; ciphertext.len()];
        let n = self
            .transport
            .read_message(ciphertext, &mut buf)
            .map_err(|_| Error::Noise)?;
        buf.truncate(n);
        Ok(buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(a: &mut Handshake, b: &mut Handshake) -> Result<(), Error> {
        while !(a.is_finished() && b.is_finished()) {
            if a.is_my_turn() {
                let m = a.write()?;
                b.read(&m)?;
            } else {
                let m = b.write()?;
                a.read(&m)?;
            }
        }
        Ok(())
    }

    #[test]
    fn handshake_and_messages() {
        let alice = Identity::generate();
        let bob = Identity::generate();
        let mut a = Handshake::initiator(&alice, Some(bob.public())).unwrap();
        let mut b = Handshake::responder(&bob).unwrap();
        run(&mut a, &mut b).unwrap();
        let mut sa = a.into_session().unwrap();
        let mut sb = b.into_session().unwrap();
        assert_eq!(sa.peer(), &bob.public());
        assert_eq!(sb.peer(), &alice.public());

        let c = sa.encrypt(b"privet").unwrap();
        assert_eq!(sb.decrypt(&c).unwrap(), b"privet");
        let c = sb.encrypt(b"i tebe").unwrap();
        assert_eq!(sa.decrypt(&c).unwrap(), b"i tebe");
    }

    #[test]
    fn wrong_peer_is_rejected() {
        let alice = Identity::generate();
        let bob = Identity::generate();
        let mallory = Identity::generate();
        let mut a = Handshake::initiator(&alice, Some(bob.public())).unwrap();
        let mut m = Handshake::responder(&mallory).unwrap();
        assert!(matches!(run(&mut a, &mut m), Err(Error::UnexpectedPeer)));
    }

    #[test]
    fn tampered_ciphertext_fails() {
        let alice = Identity::generate();
        let bob = Identity::generate();
        let mut a = Handshake::initiator(&alice, None).unwrap();
        let mut b = Handshake::responder(&bob).unwrap();
        run(&mut a, &mut b).unwrap();
        let mut sa = a.into_session().unwrap();
        let mut sb = b.into_session().unwrap();
        let mut c = sa.encrypt(b"secret").unwrap();
        c[0] ^= 1;
        assert!(sb.decrypt(&c).is_err());
    }

    #[test]
    fn session_before_finish_fails() {
        let alice = Identity::generate();
        let a = Handshake::initiator(&alice, None).unwrap();
        assert!(matches!(a.into_session(), Err(Error::HandshakeIncomplete)));
    }
}
