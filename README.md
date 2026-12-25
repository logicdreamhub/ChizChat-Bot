# ChizChat Bot

[![Tests](https://github.com/logicdreamhub/ChizChat-Bot/actions/workflows/test.yml/badge.svg)](https://github.com/logicdreamhub/ChizChat-Bot/actions/workflows/test.yml)
[![MIT license](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

**Your own chat bot, on your own server. No bot platform and no monthly bot fee.**

![A customer asks about delivery and an order, and the bot answers. Then shop staff answer a question the bot can't.](docs/demo.gif)

Customers scan a QR code and chat with your business in
[ChizChat](https://logicdreamhub.github.io/ChizChat/), a peer-to-peer chat app. The bot answers from
your FAQ and your own scripts, and your staff can step in at any time.

- **Answers FAQs for free.** A small model on your own computer finds the right answer even when
  the question is worded differently, in English, Tagalog or a mix. It sends your exact words, so
  it cannot make things up.
- **Commands in any language.** A command is a program that reads JSON and prints a reply.
- **People can take over.** Read every chat live in the ChizChat app, and answer yourself.
- **Direct and encrypted.** Messages go between the customer's device and your server over WebRTC.
- **Easy to host.** One program, with no database, web port or domain name to set up.
- **AI if you want it.** Add a Claude API key for questions the FAQ can't answer.

> **Early version.** One-to-one text chats only: no files, calls or groups yet.

## Quick start

**1. Get the ChizChat app**, version 3.5.0 or newer, to chat with your bot:
[Google Play](https://play.google.com/store/apps/details?id=com.sagitta.chizchat) or
[downloads for Android, Windows and Linux](https://github.com/logicdreamhub/ChizChat/releases/latest).
New to it? See the [user guide](https://github.com/logicdreamhub/ChizChat/blob/main/USER_GUIDE.md).

**2. Get the bot** in one of these ways. The sample command also needs Python 3.

- **Download:** take the file for your system from
  [Releases](https://github.com/logicdreamhub/ChizChat-Bot/releases) and unpack it. The Linux files
  need Ubuntu 24.04, Debian 13 or newer. Windows is new and little tested; there, write `python`
  instead of `python3` in `bot.toml`.
- **Docker:** see [Docker](docs/hosting.md#docker).
- **Build it:** with [Rust](https://rustup.rs) 1.94.1 or newer and a C compiler, run
  `cargo build --release` in a copy of this repository. The program is then in `target/release`.

**3. Start it**, in the folder with the program:

```bash
./chizchat-bot --dir my-bot init
./chizchat-bot --dir my-bot run
```

**4. Say hello:**

1. Copy the `chizchat://invite/...` link it prints.
2. In ChizChat, open **Add Friend**, paste it under **Got an invite?** and send the request. The bot
   accepts by itself.
3. Send it `balance`, or ask "Do you deliver?"

Now make it yours: edit `my-bot/bot.toml` and `my-bot/faq.md`, and start it again.

- **Better FAQ matching:** `./chizchat-bot --dir my-bot get-model` downloads the
  model once (135 MB). Without it, the bot only matches similar words.
- **QR code for a poster or website:** `./chizchat-bot --dir my-bot qr invite.png`.
  People scan it with **Add Friend > Scan a code**, in a ChizChat version with contact sharing.
- **Profile photo:** put a JPEG, PNG or WebP picture in the bot's folder and add
  `photo = "logo.png"` to `bot.toml` near `name`.

## A command is just a script

```toml
[[command]]
match = ["hello"]
description = "Say hello"
run = ["python3", "hello.py"]
```

```python
import json, sys

request = json.load(sys.stdin)
print(f"Hello {request['user']['name']}, you wrote: {request['args']}")
```

## Examples

| Example | Language | What it does |
| --- | --- | --- |
| [Online shop](examples/online-shop) | Python | Follow an order, looked up in a database |
| [Clinic](examples/clinic) | Node.js | Show free times, book and cancel |
| [School](examples/school) | PHP | Link a student's account with a one-time code, then show their balance |

## Guides

- [Your own commands](docs/commands.md)
- [FAQ answers](docs/faq.md)
- [Reading and answering chats](docs/bot-chats.md)
- [AI assistant](docs/assistant.md)
- [Keep it running, and several bots on one server](docs/hosting.md)
- [Security](docs/security.md): **read this before showing anyone private data**
- [How it works, and its limits](docs/how-it-works.md)

## Good to know

- Your customers need the [ChizChat app](https://github.com/logicdreamhub/ChizChat). It is free, but
  it is not open source.
- Phones find the bot through a small relay that the ChizChat project runs. It introduces the two
  sides, and your messages do not pass through it. If the relay is down, new connections fail.
- Some strict networks block direct connections. For those, add your own TURN server to `bot.toml`.
- Messages people send while the bot is off wait on their device until both are online.

## Ideas for what's next

Sending pictures and files, notifications for staff, replies that survive a restart, and more
examples. Want to help with one? See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

[MIT](LICENSE). It covers this bot server, not the ChizChat app.
