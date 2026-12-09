#!/usr/bin/env python3
"""Sanitize recorded stream-json fixtures so they are safe to commit.

Keeps the *shape* of every event (what the parser needs) but removes personal
data: home paths/username, account/org identifiers, plan, user-installed
skills/plugins/commands/MCP servers, and memory paths.

Usage: sanitize.py <in.jsonl> <out.jsonl> --user <name>
       sanitize.py <clean.jsonl> <out.jsonl> --user <name> --already-clean
         (re-run only the streamed-chunk pass on an already sanitized file)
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

def scrub_partials(msgs):
    """Streamed tool input arrives in `input_json_delta` chunks that can split a
    path anywhere (`"/home/al"` + `"ice/..."`), so scrubbing chunk by chunk
    misses it. Join the chunks of each content block, scrub the whole, and cut
    it back into the same number of chunks at the same offsets."""
    blocks = {}
    for i, m in enumerate(msgs):
        ev = m.get("event") if m.get("type") == "stream_event" else None
        d = (ev or {}).get("delta") or {}
        if ev and ev.get("type") == "content_block_delta" and d.get("type") == "input_json_delta":
            blocks.setdefault((m.get("session_id"), ev.get("index")), []).append(i)
        elif ev and ev.get("type") == "message_start":
            for k in [k for k in blocks if k[0] == m.get("session_id")]:
                flush(msgs, blocks.pop(k))
    for idx in blocks.values():
        flush(msgs, idx)
    return msgs

def flush(msgs, idx):
    parts = [msgs[i]["event"]["delta"]["partial_json"] for i in idx]
    whole = scrub_str("".join(parts))
    cut, pos = [], 0
    for n, p in enumerate(parts):
        end = len(whole) if n == len(parts) - 1 else min(pos + len(p), len(whole))
        cut.append(whole[pos:end])
        pos = end
    for i, c in zip(idx, cut):
        msgs[i]["event"]["delta"]["partial_json"] = c

already_clean = "--already-clean" in sys.argv
with open(src) as f:
    rows = [json.loads(line) for line in f]
if already_clean:
    msgs = [{k: v for k, v in r.items() if k != "_dir"} for r in rows]
    dirs = [r["_dir"] for r in rows]
else:
    rows = [r for r in rows if r.get("dir") != "stderr"]
    msgs = [scrub(r["msg"]) for r in rows]
    dirs = [r["dir"] for r in rows]
msgs = scrub_partials(msgs)
with open(dst, "w") as out:
    for m, d in zip(msgs, dirs):
        out.write(json.dumps(m | {"_dir": d}) + "\n")
