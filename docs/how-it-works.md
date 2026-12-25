# How it works

ChizChat finds peers with [Trystero](https://github.com/dmotz/trystero) over a small relay, then
talks over WebRTC. This is a Rust version of the part a bot needs:

| File | Purpose |
|---|---|
| `crypto.rs` | Topic hashes and signaling encryption |
| `relay.rs` | The relay connection |
| `peer.rs` | One WebRTC connection |
| `net.rs` | Rooms, and several rooms sharing a connection |
| `wire.rs` | Message framing |
| `bot.rs` | ChizChat: friend requests, messages, receipts |
| `identity.rs` | Proving who both sides are |
| `config.rs` | `bot.toml`, and the bot's own files |
| `picture.rs` | The profile photo and the QR code |
| `commands.rs` | Matching and running commands |
| `history.rs` | Saved conversations |
| `faq.rs` | Finding answers in the FAQ file |
| `meaning.rs` | The model that compares meanings |
| `assistant.rs` | The AI assistant |

`tests/vectors.json` comes from ChizChat's own Trystero build, so `cargo test` checks the
hashes and ciphers against it. Regenerate it with `tests/vectors.mjs` when ChizChat upgrades
Trystero.

## Proving who both sides are

The proof runs as Trystero's peer handshake, before any message passes in either direction:

    both    { t: 'id-hello', v: 1, key, nonce }
    both    { t: 'id-proof', sig }

`key` is a P-256 signing key and `nonce` is 32 random bytes. `sig` is ECDSA P-256/SHA-256 over these
lines joined with "\n":

    chizchat-id/1
    <room id>
    <signer's ChizChat ID>
    <signer's key>
    <other's ChizChat ID>
    <other's key>
    <other's nonce>
    <signer's DTLS fingerprint>
    <other's DTLS fingerprint>

The fingerprints stop someone in the middle: they can pass messages along, but have a separate
connection to each side, so the fingerprints differ and the signature fails. Each side takes them
from its own connection, never from a message. `tests/identity-vector.json` was made by the app.

## Limits

- Undelivered replies are kept in memory only, so a restart drops them.
- No files, calls, rooms, or offline mail (Quiver).
- After the bot crashes, a phone with the chat open can take about 15 seconds to resend.
- About 150 open chats at once (the relay's limit per connection).
- A connection whose network changes is rebuilt rather than carried over.
