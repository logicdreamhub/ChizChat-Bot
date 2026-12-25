# AI assistant

Commands here assume `chizchat-bot` is on your `PATH`; otherwise write its path, such as
`./chizchat-bot`.

Add an `[ai]` section to `bot.toml` (there is an example in it) and start the bot with a key:

```bash
ant auth login   # or set ANTHROPIC_API_KEY, ant CLI: https://platform.claude.com/docs/en/cli-sdks-libraries/cli/quickstart
chizchat-bot --dir my-bot run
```

On a server, use a key. Commands and sure FAQ answers still come first; the assistant gets everything else. It answers
from `instructions` and from the `.md` and `.txt` files in `documents` (400 KB at most), and can run
your commands for the user it is talking to, so give each one a clear `description`.

- Users' messages, your documents and the output of commands are sent to the AI service. Tell
  your users. Names and ChizChat IDs are not sent, unless a command prints them.
- The default model, Claude Opus 5.6, needs 30-day data retention on your Anthropic account.
- Every answer costs money and anyone with the invite can write, so there are daily limits. They
  start over when the bot restarts. Set a spending limit at the AI service too.
- `base_url` points it at another server that speaks Anthropic's Messages API, such as one running
  a local model. Not tested with a real one yet.
- It can be wrong. Do not let a command it can run do something that cannot be undone.
