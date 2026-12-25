# Security

Each side of a chat proves its identity with a signing key when it connects. The bot remembers
each user's key and refuses anyone else using that ID. The invite link carries the bot's own key.

- `"verified": true` means the user's app proved the same key as when they added the bot. It does
  **not** say which of your customers they are. Link accounts yourself, for example with a
  one-time code from your website, as the [school example](../examples/school) does.
- Older ChizChat versions cannot prove anything. They still work, with `"verified": false`. Set
  `verified_only = true` on every command with private data.
- A user who restored ChizChat from an old backup has a new key and is refused. Once you are sure
  it is them, stop the bot and run `forget-key <id>`.
- Message text reaches your script only as JSON, never through a shell. Keep it that way: do not
  build shell commands or SQL from it.
- Scripts run with the bot's own permissions. Run it as a user that can do only what it must.
- `data/identity.json` is the bot, with its private key. Back it up, and keep it private. If it is
  lost, everyone has to add the bot again.
