# Contributing

Thank you for helping! Bug reports, examples, translations of the sample FAQ and fixes to the
guides are as welcome as code.

- **Small fix?** Open a pull request.
- **Something bigger?** Open an issue first, so that nobody does work that can't be merged.
- **Security problem?** Don't open an issue. See [SECURITY.md](SECURITY.md).

## Run the tests

```bash
cargo test
python3 examples/test.py    # needs Python 3, Node.js 22.13+ and PHP 8.1+ with SQLite
```

Neither needs ChizChat, an API key or the FAQ model.

To try a change in a real chat, make a throwaway bot with `--dir /tmp/try init`. Don't test with a
bot your customers use.

## What to know about the code

- [How it works](docs/how-it-works.md) says what each file is for.
- The bot must stay compatible with ChizChat's own Trystero build. `tests/vectors.json` checks
  this, so don't change it to make a test pass.
- Nothing a user writes may reach a shell. Scripts get it as JSON on standard input.
- Logs must not contain messages.
- Keep changes small, and add a test when you fix a bug.

## Add an example

Make a folder in `examples` with `bot.toml`, `faq.md` and one short script. Use made-up data and
only what the language includes. Then add it to `examples/README.md` and `examples/test.py`.

By contributing you agree that your work is under the [MIT license](LICENSE).
