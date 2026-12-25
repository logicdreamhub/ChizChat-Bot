# Examples

Each folder is a complete bot with made-up data. Copy one, change `bot.toml` and `faq.md`, and
connect the script to your own system.

| Example | Language | Shows how to |
| --- | --- | --- |
| [online-shop](online-shop) | Python 3 | look something up in a database, without telling strangers about other people's orders |
| [clinic](clinic) | Node.js 22.13+ | take bookings, even when two people want the same time |
| [school](school) | PHP 8.1+ with SQLite | link a ChizChat user to an account on your website with a one-time code |

```bash
cp -r examples/online-shop my-shop
chizchat-bot --dir my-shop run
```

You can try a script without the bot. Run it in its folder and give it what the bot would:

```bash
cd examples/online-shop
echo '{"command":"order","args":"1001 4567","text":"order 1001 4567","user":{"id":"chizchat-0123456789abcdef","name":"Ana","verified":true}}' | python3 order.py
```

`python3 examples/test.py` tests all of them. It works on copies, so it leaves no files behind.
