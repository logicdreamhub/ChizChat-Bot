# Your own commands

Commands live in `bot.toml`:

```toml
[[command]]
match = ["bal", "balance"]
description = "Check your balance"
run = ["python3", "scripts/balance.py"]
timeout_seconds = 10
```

The first word of a message picks the command, in any letter case. The program runs in the
bot's folder, gets this on standard input, and whatever it prints is the reply:

```json
{
  "command": "bal",
  "args": "savings",
  "text": "Bal savings",
  "user": { "id": "chizchat-0123456789abcdef", "name": "Ana", "verified": true }
}
```

If it exits with an error or takes too long, the user gets a short apology and the details go to
the bot's log. `help` is built in. Restart the bot after editing `bot.toml`; script edits apply
at once.

ChizChat shows replies that contain Markdown lists, headings, tables, links or code as a
formatted card. It numbers lists itself, so write `1 - item` when people must answer with the number.

Three complete bots to start from, in Python, Node.js and PHP, are in [examples](../examples).
Before you show private data, read [Security](security.md).
