"""Sample command with made-up data. Replace the lookup with your own system.

Before you return anyone's real balance, set verified_only = true for this command and link the
user to an account in your system. docs/security.md and examples/school show how.
"""
import json
import sys

request = json.load(sys.stdin)
name = request["user"]["name"] or "there"

print(f"Hi {name}! Your demo balance is ₱1,250.00 (sample data, not a real account).")
