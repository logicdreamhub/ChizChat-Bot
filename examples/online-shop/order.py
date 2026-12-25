"""Looks up an order in a database.

An order number alone is easy to guess, so the customer also gives the last digits of the
phone number on the order. A wrong number and a wrong phone get the same reply, so nobody can
find out which order numbers exist.
"""
import json
import sqlite3
import sys
from contextlib import closing

STATUS = {
    "paid": "We are packing it.",
    "shipped": "It is on its way.",
    "delivered": "It was delivered.",
}


def open_shop():
    """Sample data. Connect to your shop's own database here instead."""
    db = sqlite3.connect("shop.db", timeout=5)
    with db:
        db.execute("create table if not exists orders (number text primary key, phone text, item text, status text)")
        db.executemany("insert or ignore into orders values (?, ?, ?, ?)", [
            ("1001", "09170004567", "Blue mug", "shipped"),
            ("1002", "09180001234", "Desk lamp", "paid"),
        ])
    return db


def answer(args):
    words = args.replace("#", " ").split()
    if len(words) != 2 or not (len(words[1]) == 4 and words[1].isdecimal()):
        return "Please send your order number and the last 4 digits of your phone number, like this: order 1001 4567"
    number, phone_end = words
    with closing(open_shop()) as db:
        # Always pass values with "?". Never build SQL from what someone typed.
        row = db.execute("select item, phone, status from orders where number = ?", (number,)).fetchone()
    if not row or not row[1].endswith(phone_end):
        return "I can't find that order. Please check both numbers."
    item, _, status = row
    return f"Order {number} ({item}): {STATUS.get(status, status)}"


sys.stdout.reconfigure(encoding="utf-8")
print(answer(json.load(sys.stdin)["args"]))
