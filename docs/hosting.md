# Keep it running

The bot answers only while it runs, so for real customers put it on a computer that is always on,
such as a small VPS. It opens no web port and needs no domain name.

On Linux with systemd it can start with the computer and restart after a crash. Keep each bot in
its own folder in `~/bots`; here it is called `shop`:

```bash
install -Dm755 target/release/chizchat-bot ~/.local/bin/chizchat-bot
install -Dm644 contrib/chizchat-bot@.service ~/.config/systemd/user/chizchat-bot@.service
mkdir -p ~/bots
~/.local/bin/chizchat-bot --dir ~/bots/shop init      # or move your bot's folder there
systemctl --user daemon-reload
systemctl --user enable --now chizchat-bot@shop
loginctl enable-linger    # start at boot, before anyone logs in
```

| To | Run |
| --- | --- |
| See if it runs | `systemctl --user status chizchat-bot@shop` |
| Apply changes to `bot.toml`, `faq.md` or the photo | `systemctl --user restart chizchat-bot@shop` |
| Stop it until the next boot | `systemctl --user stop chizchat-bot@shop` |
| Stop it for good | `systemctl --user disable --now chizchat-bot@shop` |
| Read the log | `tail -f ~/bots/shop/data/logs/bot.*.log` |

After building a new version, run the first `install` line again, then restart each bot. A bot is
offline while its computer sleeps, so turn off automatic sleep.

## Docker

The image has the bot and Python 3. For Node.js or PHP commands, make your own image `FROM` it.

```bash
mkdir shop
alias shop='docker run --rm -u "$(id -u):$(id -g)" -v "$PWD/shop:/bot" ghcr.io/logicdreamhub/chizchat-bot'
shop init        # makes shop/bot.toml; also: shop invite, shop get-model, shop owner-code
docker run -d --name shop --restart unless-stopped --network host \
  -u "$(id -u):$(id -g)" -v "$PWD/shop:/bot" ghcr.io/logicdreamhub/chizchat-bot
```

After editing its files, run `docker restart shop`. `--network host` lets phones reach the bot
directly more often. To build the image yourself:

```bash
cargo build --release
mkdir -p dist/docker/amd64 && cp target/release/chizchat-bot dist/docker/amd64/
docker build -t chizchat-bot .
```

## Several bots on one server

Give each bot its own folder and start it by name, for example
`systemctl --user enable --now chizchat-bot@clinic`. Each has its own name, photo, FAQ, chats and
QR code.

- **Never copy a bot's `data` folder to make another bot.** It holds the bot's identity, so both
  would claim to be the same one. Make each new bot with `init`, or from an example.
- One bot uses about 20 MB of memory, or about 500 MB with the FAQ model (650 MB while starting).
- Bots can share the downloaded model on disk: `ln -s ~/bots/shop/model ~/bots/clinic/model`.
  Each still loads its own copy into memory.
- Bots under the same Linux user can read each other's files. For different companies, use a
  separate Linux user for each.

## Back up

Copy the whole folder while the bot is stopped, and keep the copy private. `data/identity.json` is
the bot itself: without it, everyone has to add the bot again.
