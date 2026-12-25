//! Hashes and ciphers exactly as Trystero (@trystero-p2p/core 0.25) and ChizChat use them.
//! Anything that differs by one byte here means peers silently never find each other.

use aes_gcm::{
    AesGcm, Nonce,
    aead::{Aead, KeyInit, consts::{U12, U16}},
    aes::Aes256,
};
use anyhow::{Context, Result, anyhow};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use sha1::Sha1;
use sha2::{Digest, Sha256};

const LIB: &str = "Trystero";

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn random_hex(n: usize) -> String {
    let mut buf = vec![0u8; n];
    rand::fill(&mut buf[..]);
    hex(&buf)
}

fn base36(mut n: u8) -> String {
    const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut out = Vec::new();
    loop {
        out.push(DIGITS[(n % 36) as usize]);
        n /= 36;
        if n == 0 {
            break;
        }
    }
    out.reverse();
    String::from_utf8(out).expect("ascii")
}

/// Trystero's topic hash: SHA-1 with each byte written in base 36, unpadded.
fn topic_hash(s: &str) -> String {
    Sha1::digest(s.as_bytes()).iter().map(|b| base36(*b)).collect()
}

/// The topic everyone in a room announces on.
pub fn root_topic(app_id: &str, room_id: &str) -> String {
    topic_hash(&format!("{LIB}@{app_id}@{room_id}"))
}

/// The topic one peer of a room receives its offers and answers on.
pub fn peer_topic(app_id: &str, room_id: &str, peer: &str) -> String {
    topic_hash(&format!("{LIB}@{app_id}@{room_id}@{peer}"))
}

/// Names a room inside a connection that several rooms share.
pub fn room_token(app_id: &str, room_id: &str) -> String {
    hex(&Sha256::digest(format!("{LIB}:{app_id}:{room_id}").as_bytes()))
}

/// Encrypts the signaling of one room (ChizChat sets no Trystero password).
pub struct RoomCipher(AesGcm<Aes256, U16>);

impl RoomCipher {
    pub fn new(app_id: &str, room_id: &str) -> Self {
        let key = Sha256::digest(format!(":{app_id}:{room_id}").as_bytes());
        Self(AesGcm::new_from_slice(&key).expect("32-byte key"))
    }

    pub fn encrypt(&self, plain: &str) -> String {
        let mut iv = [0u8; 16];
        rand::fill(&mut iv);
        let ct = self.0.encrypt(&Nonce::<U16>::from(iv), plain.as_bytes()).expect("encrypt");
        let iv = iv.iter().map(u8::to_string).collect::<Vec<_>>().join(",");
        format!("{iv}${}", B64.encode(ct))
    }

    pub fn decrypt(&self, raw: &str) -> Result<String> {
        let (iv, ct) = raw.split_once('$').context("no IV")?;
        let iv: Vec<u8> = iv.split(',').map(str::parse).collect::<Result<_, _>>()?;
        let iv: [u8; 16] = iv.try_into().map_err(|_| anyhow!("bad IV length"))?;
        let plain = self
            .0
            .decrypt(&Nonce::<U16>::from(iv), B64.decode(ct)?.as_slice())
            .map_err(|_| anyhow!("wrong key"))?;
        Ok(String::from_utf8(plain)?)
    }
}

/// ChizChat's side channel over the relay (src/trysteroVps.ts), used here for the inbox that
/// friends "knock" on when they want a connection.
pub struct SideChannel {
    pub topic: String,
    cipher: AesGcm<Aes256, U12>,
}

impl SideChannel {
    pub fn new(seed: &str) -> Self {
        let key = Sha256::digest(format!("chizchat-side-key|{seed}").as_bytes());
        Self {
            topic: hex(&Sha1::digest(format!("chizchat-side|{seed}").as_bytes())),
            cipher: AesGcm::new_from_slice(&key).expect("32-byte key"),
        }
    }

    /// Only the app knocks; the bot reads. Kept to test `open`.
    #[cfg(test)]
    pub fn seal(&self, msg: &serde_json::Value) -> String {
        let mut iv = [0u8; 12];
        rand::fill(&mut iv);
        let ct = self
            .cipher
            .encrypt(&Nonce::<U12>::from(iv), msg.to_string().as_bytes())
            .expect("encrypt");
        format!("{}.{}", B64.encode(iv), B64.encode(ct))
    }

    pub fn open(&self, sealed: &str) -> Result<serde_json::Value> {
        let (iv, ct) = sealed.split_once('.').context("not sealed")?;
        let iv: [u8; 12] = B64.decode(iv)?.try_into().map_err(|_| anyhow!("bad IV length"))?;
        let plain = self
            .cipher
            .decrypt(&Nonce::<U12>::from(iv), B64.decode(ct)?.as_slice())
            .map_err(|_| anyhow!("wrong key"))?;
        Ok(serde_json::from_slice(&plain)?)
    }
}

/// The relay's name for someone's online state.
pub fn presence_key(peer_id: &str) -> String {
    hex(&Sha1::digest(format!("chizchat-presence|{peer_id}").as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Expected values were produced by the JavaScript side; see tests/vectors.mjs.
    #[test]
    fn matches_javascript() {
        let v: serde_json::Value =
            serde_json::from_str(include_str!("../tests/vectors.json")).unwrap();
        let s = |k: &str| v[k].as_str().unwrap().to_string();
        assert_eq!(root_topic("chizchat-p2p", "room-1"), s("rootTopic"));
        assert_eq!(peer_topic("chizchat-p2p", "room-1", "AbC123"), s("peerTopic"));
        assert_eq!(room_token("chizchat-p2p", "room-1"), s("roomToken"));
        assert_eq!(presence_key("chizchat-0011223344556677"), s("presenceKey"));
        let cipher = RoomCipher::new("chizchat-p2p", "room-1");
        assert_eq!(cipher.decrypt(&s("cipherText")).unwrap(), "hello ₱");
        let side = SideChannel::new("inbox|chizchat-0011223344556677");
        assert_eq!(side.topic, s("sideTopic"));
        assert_eq!(side.open(&s("sealed")).unwrap()["t"], "knock");
    }

    #[test]
    fn side_channel_round_trips() {
        let side = SideChannel::new("a");
        let sealed = side.seal(&serde_json::json!({ "t": "knock" }));
        assert_eq!(side.open(&sealed).unwrap()["t"], "knock");
        assert!(SideChannel::new("b").open(&sealed).is_err());
    }

    #[test]
    fn round_trips_and_rejects_other_rooms() {
        let a = RoomCipher::new("app", "a");
        let sealed = a.encrypt("secret");
        assert_eq!(a.decrypt(&sealed).unwrap(), "secret");
        assert!(RoomCipher::new("app", "b").decrypt(&sealed).is_err());
        assert!(a.decrypt("garbage").is_err());
    }
}
