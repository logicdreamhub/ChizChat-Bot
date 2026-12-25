//! Proof that the peer in a user's room is that user, and that we are the bot they added.
//! The counterpart in the app is src/identity.ts; the signed text must match it exactly.

use anyhow::{Context, Result, bail};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64U};
use p256::{
    ecdsa::{Signature, SigningKey, VerifyingKey, signature::{Signer, Verifier}},
    pkcs8::{DecodePublicKey, EncodePublicKey},
};
use serde_json::{Value, json};

pub struct Identity {
    signing: SigningKey,
    /// Base64url of the public key in SPKI form, as WebCrypto exports it.
    pub key: String,
}

impl Identity {
    pub fn generate() -> (Self, String) {
        loop {
            let mut secret = [0u8; 32];
            rand::fill(&mut secret[..]);
            let text = B64U.encode(secret);
            // Fails only for the few values outside the curve's range.
            if let Ok(id) = Self::from_secret(&text) {
                return (id, text);
            }
        }
    }

    pub fn from_secret(text: &str) -> Result<Self> {
        let signing = SigningKey::from_slice(&B64U.decode(text)?)?;
        let spki = signing.verifying_key().to_public_key_der().context("public key")?;
        Ok(Self { key: B64U.encode(spki.as_bytes()), signing })
    }

    fn sign(&self, text: &str) -> String {
        let signature: Signature = self.signing.sign(text.as_bytes());
        B64U.encode(signature.to_bytes())
    }
}

/// True for something that can be a signing key.
pub fn is_key(key: &str) -> bool {
    key.len() < 1024 && public_key(key).is_ok()
}

fn public_key(key: &str) -> Result<VerifyingKey> {
    Ok(VerifyingKey::from_public_key_der(&B64U.decode(key)?)?)
}

fn verify(key: &str, text: &str, signature: &str) -> Result<()> {
    let signature = Signature::from_slice(&B64U.decode(signature)?)?;
    public_key(key)?.verify(text.as_bytes(), &signature).context("signature does not match")
}

struct Party<'a> {
    id: &'a str,
    key: &'a str,
    fingerprint: &'a str,
}

fn proof_text(room: &str, signer: &Party, other: &Party, others_nonce: &str) -> String {
    [
        "chizchat-id/1", room,
        signer.id, signer.key, other.id, other.key, others_nonce,
        signer.fingerprint, other.fingerprint,
    ].join("\n")
}

pub fn fingerprint_of(sdp: &str) -> Option<String> {
    let line = sdp.lines().find_map(|l| l.strip_prefix("a=fingerprint:"))?;
    Some(line.trim().to_lowercase())
}

/// Both ends of one connection, from our own descriptions of it.
#[derive(Clone, Default)]
pub struct Fingerprints {
    pub ours: String,
    pub theirs: String,
}

/// One handshake with one peer in one room.
pub struct Handshake {
    nonce: String,
    their_key: Option<String>,
}

pub enum Step {
    /// Send this and wait for their next message.
    Reply(Value),
    /// They proved to hold this key.
    Proven(String),
}

/// What a handshake is about: the room, us, and who the other side has to be.
pub struct Scope<'a> {
    pub room: &'a str,
    pub our_id: &'a str,
    pub their_id: &'a str,
    pub prints: &'a Fingerprints,
}

impl Handshake {
    /// Returns our opening message too.
    pub fn start(me: &Identity) -> (Self, Value) {
        let mut nonce = [0u8; 32];
        rand::fill(&mut nonce[..]);
        let nonce = B64U.encode(nonce);
        let hello = json!({ "t": "id-hello", "v": 1, "key": me.key, "nonce": nonce });
        (Self { nonce, their_key: None }, hello)
    }

    /// True until they send something.
    pub fn untouched(&self) -> bool {
        self.their_key.is_none()
    }

    pub fn receive(&mut self, me: &Identity, scope: &Scope, msg: &Value) -> Result<Step> {
        let prints = scope.prints;
        if prints.ours.is_empty() || prints.theirs.is_empty() {
            bail!("connection has no fingerprint");
        }
        let field = |k: &str| msg[k].as_str().filter(|s| (16..=1024).contains(&s.len()));
        let ours = Party { id: scope.our_id, key: &me.key, fingerprint: &prints.ours };
        match (&self.their_key, msg["t"].as_str()) {
            (None, Some("id-hello")) if msg["v"] == 1 => {
                let (key, nonce) = (field("key").context("no key")?, field("nonce").context("no nonce")?);
                if key == me.key {
                    bail!("that is our own key");
                }
                public_key(key)?;
                let them = Party { id: scope.their_id, key, fingerprint: &prints.theirs };
                let sig = me.sign(&proof_text(scope.room, &ours, &them, nonce));
                self.their_key = Some(key.into());
                Ok(Step::Reply(json!({ "t": "id-proof", "sig": sig })))
            }
            (Some(key), Some("id-proof")) => {
                let them = Party { id: scope.their_id, key, fingerprint: &prints.theirs };
                verify(key, &proof_text(scope.room, &them, &ours, &self.nonce), field("sig").context("no signature")?)?;
                Ok(Step::Proven(key.clone()))
            }
            _ => bail!("unexpected handshake message"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOM: &str = "chizchat-dm-a-b";

    fn prints(ours: &str, theirs: &str) -> Fingerprints {
        Fingerprints { ours: ours.into(), theirs: theirs.into() }
    }

    /// Ana (true key, id "ana") and the bot, with whatever each believes about the connection.
    fn meet(room_a: &str, a_print: &Fingerprints, b_print: &Fingerprints, a_id: &str) -> Result<String> {
        let (ana, _) = Identity::generate();
        let (bot, _) = Identity::generate();
        let sa = Scope { room: room_a, our_id: a_id, their_id: "bot", prints: a_print };
        let sb = Scope { room: ROOM, our_id: "bot", their_id: "ana", prints: b_print };
        let (mut ha, hello_a) = Handshake::start(&ana);
        let (mut hb, hello_b) = Handshake::start(&bot);
        let Step::Reply(proof_a) = ha.receive(&ana, &sa, &hello_b)? else { bail!("?") };
        let Step::Reply(_) = hb.receive(&bot, &sb, &hello_a)? else { bail!("?") };
        match hb.receive(&bot, &sb, &proof_a)? {
            Step::Proven(key) if key == ana.key => Ok(key),
            _ => bail!("wrong outcome"),
        }
    }

    #[test]
    fn only_the_real_peer_on_this_connection_passes() {
        let (a, b) = (prints("x", "y"), prints("y", "x"));
        meet(ROOM, &a, &b, "ana").unwrap();
        assert!(meet("chizchat-dm-other", &a, &b, "ana").is_err(), "proof from another room");
        assert!(meet(ROOM, &prints("x", "m"), &prints("y", "m"), "ana").is_err(), "relayed");
        assert!(meet(ROOM, &a, &b, "eve").is_err(), "another id");
        assert!(meet(ROOM, &a, &prints("", ""), "ana").is_err(), "no fingerprints");
    }

    #[test]
    fn replays_and_reflections_fail() {
        let (bot, _) = Identity::generate();
        let (ana, _) = Identity::generate();
        let p = prints("y", "x");
        let scope = Scope { room: ROOM, our_id: "bot", their_id: "ana", prints: &p };
        let (mut h, hello) = Handshake::start(&bot);
        assert!(h.receive(&bot, &scope, &hello).is_err(), "our own hello");
        // A proof recorded against an earlier nonce.
        let (mut old, _) = Handshake::start(&bot);
        let (_, hello_ana) = Handshake::start(&ana);
        old.receive(&bot, &scope, &hello_ana).unwrap();
        let them = Party { id: "ana", key: &ana.key, fingerprint: "x" };
        let us = Party { id: "bot", key: &bot.key, fingerprint: "y" };
        let sig = ana.sign(&proof_text(ROOM, &them, &us, &old.nonce));
        let proof = json!({ "t": "id-proof", "sig": sig });
        assert!(matches!(old.receive(&bot, &scope, &proof), Ok(Step::Proven(_))));
        h.receive(&bot, &scope, &hello_ana).unwrap();
        assert!(h.receive(&bot, &scope, &proof).is_err(), "replay");
        // Out of order.
        assert!(Handshake::start(&bot).0.receive(&bot, &scope, &proof).is_err());
    }

    #[test]
    fn matches_the_app() {
        // Made by tests/identity-vector.mjs with WebCrypto, as the app does it.
        let v: Value = serde_json::from_str(include_str!("../tests/identity-vector.json")).unwrap();
        let s = |k: &str| v[k].as_str().unwrap();
        assert_eq!(Identity::from_secret(s("secret")).unwrap().key, s("key"));
        verify(s("key"), s("text"), s("sig")).unwrap();
        assert!(verify(s("key"), &format!("{} ", s("text")), s("sig")).is_err());
        let a = Party { id: "chizchat-a", key: s("key"), fingerprint: "sha-256 aa" };
        let b = Party { id: "chizchat-b", key: "otherkey", fingerprint: "sha-256 bb" };
        assert_eq!(proof_text("room", &a, &b, "nonce"), s("text"));
        assert_eq!(fingerprint_of("v=0\r\na=fingerprint:sha-256 AA:BB\r\n").unwrap(), "sha-256 aa:bb");
    }
}
