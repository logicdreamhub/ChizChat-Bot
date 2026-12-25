"""Runs the example scripts the way the bot does: JSON on standard input, the reply on standard output."""
import json
import re
import shutil
import subprocess
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

HERE = Path(__file__).parent
ANA, BEN = "chizchat-00000000000000aa", "chizchat-00000000000000bb"


class Bot:
    def __init__(self, tmp, name, *run):
        self.dir, self.run = Path(tmp) / name, run
        shutil.copytree(HERE / name, self.dir, ignore=shutil.ignore_patterns("*.db*", "data"))

    def send(self, text, user=ANA):
        word, _, args = text.partition(" ")
        request = {"command": word.lower(), "args": args, "text": text, "user": {"id": user, "name": "Test", "verified": True}}
        return self.shell(*self.run, given=json.dumps(request))

    def shell(self, *run, given=""):
        r = subprocess.run(run, cwd=self.dir, input=given, capture_output=True, encoding="utf-8", timeout=30)
        assert r.returncode == 0, r.stderr
        return r.stdout.strip()


def has(reply, wanted):
    assert wanted in reply, f"expected {wanted!r} in {reply!r}"


def online_shop(tmp):
    shop = Bot(tmp, "online-shop", "python3", "order.py")
    has(shop.send("order 1001 4567"), "Blue mug")
    has(shop.send("order #1002 1234"), "packing")
    has(shop.send("order"), "like this")
    assert shop.send("order 1001 0000") == shop.send("order 9999 0000"), "a wrong phone must look like a wrong order"
    has(shop.send("order 1'or'1'='1 4567"), "can't find")


def clinic(tmp):
    bot = Bot(tmp, "clinic", "node", "clinic.mjs")
    codes = re.findall(r'"book (\S+)"', bot.send("slots"))
    assert len(codes) == 6, codes
    has(bot.send("mine"), "no booking")
    # Many people want the same time in the same moment.
    with ThreadPoolExecutor(8) as pool:
        replies = list(pool.map(lambda i: bot.send(f"book {codes[0]}", f"chizchat-{i:016x}"), range(8)))
    assert sum("Booked" in r for r in replies) == 1, replies
    has(bot.send(f"book {codes[1]}"), "Booked")
    has(bot.send(f"book {codes[2]}"), "already have")
    has(bot.send("mine", BEN), "no booking")
    assert codes[1] not in bot.send("slots")
    has(bot.send("cancel"), "Cancelled")
    has(bot.send("slots"), codes[1])
    has(bot.send("book nonsense"), "don't know that time")


def school(tmp):
    bot = Bot(tmp, "school", "php", "school.php")
    has(bot.send("tuition"), "connect your account first")
    code = bot.shell("php", "make-code.php", "S-001").split()[-1]
    has(bot.send(f"link {code.lower()}"), "is connected")
    has(bot.send("tuition"), "Maria Santos: ₱12,500.00")
    has(bot.send(f"link {code}", BEN), "wrong or too old")
    has(bot.send("tuition", BEN), "connect your account first")
    has(bot.send("unlink"), "disconnected")
    has(bot.send("tuition"), "connect your account first")
    for _ in range(4):
        bot.send("link 00000000", BEN)
    good = bot.shell("php", "make-code.php", "S-002").split()[-1]
    has(bot.send(f"link {good}", BEN), "Too many tries")
    has(bot.send(f"link {good}"), "is connected")


with tempfile.TemporaryDirectory() as tmp:
    for test in (online_shop, clinic, school):
        test(tmp)
        print(f"{test.__name__}: ok")
