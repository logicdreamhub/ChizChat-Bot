# FAQ answers

Commands here assume `chizchat-bot` is on your `PATH`; otherwise write its path, such as
`./chizchat-bot`.

Write your questions and answers in `faq.md` and add this to `bot.toml` (new bots have both):

```toml
[faq]
file = "faq.md"
```

```markdown
## Do you deliver?
## Nagdedeliver ba kayo?
Yes, within Metro Manila. Delivery takes 1 to 2 days.
```

Then download the model that recognises other wordings, once (135 MB, from huggingface.co):

```bash
chizchat-bot --dir my-bot get-model
```

- The bot sends the answer exactly as written. It is free, and messages never leave your computer.
  The model only finds the question that means the same; it cannot write, so it cannot invent.
- It answers directly only when it is very sure. Otherwise it offers up to three close questions
  to choose from by number, but never greetings or thanks. Each extra wording you write in `faq.md` makes a direct answer likelier.
- In our tests of 84 English, Tagalog and Taglish questions with one English wording each, the
  right question was among the model's best three for 81. Try your own before relying on it.
- The model needs about 500 MB of memory (650 MB while starting) and no graphics card. Without it
  the bot still works, but only matches words, their other forms and typing mistakes.
- When nothing fits, it says staff will reply, messages the bot's owners and marks the chat
  **Needs an answer** in Bot chats. This needs an owner and saved chats; otherwise it sends `fallback`.
- `data/logs` has one file a day, for 14 days, with what the FAQ chose and how close it was. It
  names customers but never holds their messages.
- With an `[ai]` section, the assistant gets everything the FAQ has no sure answer for.
- Try a question: `chizchat-bot --dir my-bot ask "do you deliver"`. Restart the bot after changes.

The model is [multilingual-e5-small](https://huggingface.co/intfloat/multilingual-e5-small) by
intfloat, MIT license. It is downloaded, not included here.
