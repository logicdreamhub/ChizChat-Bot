# Reading and answering chats in ChizChat

Commands here assume `chizchat-bot` is on your `PATH`; otherwise write its path, such as
`./chizchat-bot`.

```bash
chizchat-bot --dir my-bot owner-code
```

Send the bot the `/owner ...` line it prints. A **Bot chats** bar then appears in your chat with
the bot. It shows every conversation, live. Write in one, or tap **Take over**, and the bot stays
silent there until you give the chat back, or for 30 minutes after your last message.

- The code works once, for 10 minutes. Whoever sends it can read everyone's chats.
- `owners` lists the owners. `remove-owner <id>` removes one; stop the bot first.
- Chats are saved in `data/history`, for `keep_days` days. Users are told so once, with the
  `notice` in `bot.toml`. `keep_days = 0` saves nothing and turns this off.
- The view needs the bot to be running. There are no notifications for new messages yet.
