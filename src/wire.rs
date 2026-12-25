//! Trystero's data channel framing.
//!
//! Outer frame: which room of the shared connection a packet belongs to, or a notice that the
//! sender entered or left a room. Inner frame: one chunk of an "action" (a named message).

use std::collections::HashMap;

use anyhow::{Result, bail};
use serde_json::Value;

const TYPE_LEN: usize = 32;
const HEADER: usize = 36;
const CHUNK: usize = 16 * 1024 - HEADER;

/// One incoming message may not grow past this; profile pictures and pasted images fit.
const MAX_MESSAGE: usize = 16 * 1024 * 1024;
/// Unfinished messages per connection. A well-behaved peer has one or two.
const MAX_PARTIAL: usize = 32;

#[derive(Debug, PartialEq)]
pub enum Frame<'a> {
    Room { token: &'a str, payload: &'a [u8] },
    Presence { token: &'a str, present: bool },
}

pub fn room_frame(token: &str, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(3 + token.len() + payload.len());
    out.push(1);
    out.extend((token.len() as u16).to_be_bytes());
    out.extend(token.as_bytes());
    out.extend(payload);
    out
}

pub fn presence_frame(token: &str, present: bool) -> Vec<u8> {
    let mut out = vec![2, present as u8];
    out.extend((token.len() as u16).to_be_bytes());
    out.extend(token.as_bytes());
    out
}

pub fn parse_frame(data: &[u8]) -> Option<Frame<'_>> {
    let (len_at, present) = match data.first()? {
        1 => (1, None),
        2 => (2, Some(*data.get(1)? == 1)),
        _ => return None,
    };
    let len = u16::from_be_bytes([*data.get(len_at)?, *data.get(len_at + 1)?]) as usize;
    let start = len_at + 2;
    let token = std::str::from_utf8(data.get(start..start + len)?).ok()?;
    if token.is_empty() {
        return None;
    }
    Some(match present {
        None => Frame::Room { token, payload: &data[start + len..] },
        Some(present) => Frame::Presence { token, present },
    })
}

#[derive(Debug, PartialEq)]
pub enum Payload {
    Text(String),
    Json(Value),
    Binary(Vec<u8>),
}

/// Split one message into chunks. `nonce` tells concurrent messages of one type apart.
pub fn encode_action(kind: &str, nonce: u16, payload: &Payload) -> Vec<Vec<u8>> {
    assert!(kind.len() <= TYPE_LEN, "action name too long");
    let json;
    let (bytes, flags): (&[u8], u8) = match payload {
        Payload::Text(s) => (s.as_bytes(), 0),
        Payload::Json(v) => {
            json = v.to_string();
            (json.as_bytes(), 8)
        }
        Payload::Binary(b) => (b, 4 | 8),
    };
    let total = bytes.len().div_ceil(CHUNK).max(1);
    (0..total)
        .map(|i| {
            let part = &bytes[i * CHUNK..bytes.len().min((i + 1) * CHUNK)];
            let mut out = vec![0u8; HEADER];
            out[..kind.len()].copy_from_slice(kind.as_bytes());
            out[32..34].copy_from_slice(&nonce.to_be_bytes());
            out[34] = flags | (i + 1 == total) as u8;
            out[35] = ((i + 1) as f64 / total as f64 * 255.0).round() as u8;
            out.extend(part);
            out
        })
        .collect()
}

/// Puts chunks back together. One per connection.
#[derive(Default)]
pub struct Assembler {
    partial: HashMap<(String, String, u16), Vec<u8>>,
}

impl Assembler {
    /// Returns the action name and payload once the last chunk of a message arrives.
    pub fn push(&mut self, room: &str, data: &[u8]) -> Result<Option<(String, Payload)>> {
        if data.len() < HEADER {
            bail!("short chunk");
        }
        let kind = std::str::from_utf8(&data[..TYPE_LEN])?.trim_end_matches('\0').to_string();
        let nonce = u16::from_be_bytes([data[32], data[33]]);
        let tag = data[34];
        let key = (room.to_string(), kind, nonce);
        if !self.partial.contains_key(&key) && self.partial.len() >= MAX_PARTIAL {
            bail!("too many unfinished messages");
        }
        let buf = self.partial.entry(key.clone()).or_default();
        // Metadata chunks only accompany file transfers, which the bot does not take.
        if tag & 2 == 0 {
            if buf.len() + data.len() - HEADER > MAX_MESSAGE {
                self.partial.remove(&key);
                bail!("message too large");
            }
            buf.extend(&data[HEADER..]);
        }
        if tag & 1 == 0 {
            return Ok(None);
        }
        let bytes = self.partial.remove(&key).unwrap_or_default();
        let payload = if tag & 4 != 0 {
            Payload::Binary(bytes)
        } else if tag & 8 != 0 {
            Payload::Json(serde_json::from_slice(&bytes)?)
        } else {
            Payload::Text(String::from_utf8(bytes)?)
        };
        Ok(Some((key.1, payload)))
    }

    /// Forget half-received messages of a room the peer left.
    pub fn clear_room(&mut self, room: &str) {
        self.partial.retain(|(r, _, _), _| r != room);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn outer_frames() {
        assert_eq!(
            parse_frame(&room_frame("tok", b"hi")),
            Some(Frame::Room { token: "tok", payload: b"hi" })
        );
        for present in [true, false] {
            assert_eq!(
                parse_frame(&presence_frame("tok", present)),
                Some(Frame::Presence { token: "tok", present })
            );
        }
        for bad in [&b""[..], &[1], &[1, 0, 9, b'a'], &[2, 1, 0], &[1, 0, 0], &[9, 0, 1, b'a']] {
            assert_eq!(parse_frame(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn long_messages_are_chunked_and_rejoined() {
        let msg = Payload::Json(json!({ "text": "₱".repeat(20_000) }));
        let chunks = encode_action("dm", 7, &msg);
        assert!(chunks.len() > 1 && chunks.iter().all(|c| c.len() <= 16 * 1024));
        let mut asm = Assembler::default();
        let (last, first) = chunks.split_last().unwrap();
        for c in first {
            assert_eq!(asm.push("r", c).unwrap(), None);
        }
        assert_eq!(asm.push("r", last).unwrap(), Some(("dm".into(), msg)));
        assert!(asm.partial.is_empty());
    }

    #[test]
    fn empty_text_is_one_chunk() {
        let chunks = encode_action("@_hsready", 0, &Payload::Text(String::new()));
        assert_eq!(chunks.len(), 1);
        assert_eq!(
            Assembler::default().push("r", &chunks[0]).unwrap(),
            Some(("@_hsready".into(), Payload::Text(String::new())))
        );
    }

    #[test]
    fn unfinished_messages_are_limited() {
        let mut asm = Assembler::default();
        let mut chunk = encode_action("dm", 0, &Payload::Text("x".into())).remove(0);
        chunk[34] = 0; // never the last chunk
        for n in 0..MAX_PARTIAL as u16 {
            chunk[32..34].copy_from_slice(&n.to_be_bytes());
            asm.push("r", &chunk).unwrap();
        }
        chunk[32..34].copy_from_slice(&999u16.to_be_bytes());
        assert!(asm.push("r", &chunk).is_err());
        asm.clear_room("r");
        assert!(asm.push("r", &chunk).is_ok());
    }
}
