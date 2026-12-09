#!/usr/bin/env python3
"""Sanitize recorded stream-json fixtures so they are safe to commit.

Keeps the *shape* of every event (what the parser needs) but removes personal
data: home paths/username, account/org identifiers, plan, user-installed
skills/plugins/commands/MCP servers, and memory paths.

Usage: sanitize.py <in.jsonl> <out.jsonl> --user <name>
"""
import json, re, sys

src, dst = sys.argv[1], sys.argv[2]
user = sys.argv[sys.argv.index("--user") + 1]

SENSITIVE_KEY = re.compile(r"(account|organization|org_?id|email|subscription|plan|credential|token_source|apiKeySource)", re.I)
# Lists that enumerate the user's own setup: keep at most N generic entries.
SETUP_LISTS = {"commands", "skills", "slash_commands", "terminal_slash_commands", "agents",
               "plugins", "mcp_servers", "memory_paths", "output_styles", "models", "account_skills"}

def scrub_str(s: str) -> str:
    s = s.replace(f"/home/{user}", "/home/user").replace(f"-home-{user}-", "-home-user-")
    s = re.sub(r"[\w.+-]+@[\w-]+\.[\w.]+", "user@example.com", s)
    s = re.sub(rf"\b{re.escape(user)}\b", "user", s)  # also catches paths split across stream chunks
    return s

def placeholder(item, key):
    """Same shape as a real entry, with every string value replaced."""
    if isinstance(item, dict):
        return {k: placeholder(v, k) for k, v in item.items()}
    if isinstance(item, list):
        return [placeholder(x, key) for x in item[:1]]
    if isinstance(item, str):
        return f"example-{key}"
    return item

def scrub(obj, key=None):
    if isinstance(obj, dict):
        out = {}
        for k, v in obj.items():
            if SENSITIVE_KEY.search(k) and not isinstance(v, (dict, list, bool)) and v is not None:
                out[k] = "REDACTED"
            else:
                out[k] = scrub(v, k)
        return out
    if isinstance(obj, list):
        if key in SETUP_LISTS:
            return [placeholder(x, key) for x in obj[:1]]
        return [scrub(x, key) for x in obj]
    if isinstance(obj, str):
        return scrub_str(obj)
    return obj

with open(src) as f, open(dst, "w") as out:
    for line in f:
        row = json.loads(line)
        if row.get("dir") == "stderr":
            continue
        row.pop("t", None)
        out.write(json.dumps(scrub(row["msg"]) | {"_dir": row["dir"]}) + "\n")
