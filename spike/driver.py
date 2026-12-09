#!/usr/bin/env python3
"""P0 spike driver: talk to `claude` (in the spike container) over stream-json.

Records every stdout/stdin line to a JSONL fixture so the Rust parser can be
built against real data. Scenario:
  0. initialize control handshake
  1. edit a file          (acceptEdits -> no permission prompt expected)
  2. run a Bash command   (permission prompt -> allow)
  3. delete a file        (permission prompt -> deny)
  4. long turn            (interrupt mid-turn)
"""
import json, os, subprocess, sys, threading, time, queue, uuid

HERE = os.path.dirname(os.path.abspath(__file__))
OUT = sys.argv[1] if len(sys.argv) > 1 else os.path.join(HERE, "fixtures", "session.jsonl")
os.makedirs(os.path.dirname(OUT), exist_ok=True)

cmd = [os.path.join(HERE, "run.sh"), "-i", "--",
       "claude", "-p",
       "--input-format", "stream-json", "--output-format", "stream-json",
       "--include-partial-messages", "--verbose",
       "--permission-prompts", "host",
       "--permission-mode", os.environ.get("MODE", "acceptEdits"),
       "--model", "haiku"] + os.environ.get("EXTRA", "").split()

proc = subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                        stderr=subprocess.PIPE, text=True, bufsize=1)
log = open(OUT, "w")
events: "queue.Queue[dict]" = queue.Queue()
lock = threading.Lock()

def record(direction, obj):
    with lock:
        log.write(json.dumps({"dir": direction, "t": round(time.time(), 3), "msg": obj}) + "\n")
        log.flush()

def reader():
    for line in proc.stdout:
        line = line.strip()
        if not line:
            continue
        try:
            obj = json.loads(line)
        except json.JSONDecodeError:
            obj = {"_raw": line}
        record("out", obj)
        events.put(obj)
    events.put({"type": "_eof"})

def err_reader():
    for line in proc.stderr:
        record("stderr", {"line": line.rstrip()})

threading.Thread(target=reader, daemon=True).start()
threading.Thread(target=err_reader, daemon=True).start()

def send(obj):
    record("in", obj)
    proc.stdin.write(json.dumps(obj) + "\n")
    proc.stdin.flush()

def user(text):
    send({"type": "user", "session_id": "", "parent_tool_use_id": None,
          "message": {"role": "user", "content": text}})

def control(subtype, **kw):
    rid = "req_" + uuid.uuid4().hex[:8]
    send({"type": "control_request", "request_id": rid, "request": {"subtype": subtype, **kw}})
    return rid

def respond(request_id, payload):
    send({"type": "control_response",
          "response": {"subtype": "success", "request_id": request_id, "response": payload}})

def pump(until, on_permission=None, timeout=120, on_event=None):
    """Consume events until `until(ev)` is true. Returns that event."""
    deadline = time.time() + timeout
    while time.time() < deadline:
        try:
            ev = events.get(timeout=1)
        except queue.Empty:
            continue
        t = ev.get("type")
        if on_event:
            on_event(ev)
        if t == "control_request" and ev.get("request", {}).get("subtype") == "can_use_tool":
            req = ev["request"]
            print(f"  ↳ permission request: {req.get('tool_name')} {json.dumps(req.get('input'))[:120]}")
            decision = on_permission(req) if on_permission else {"behavior": "deny", "message": "no handler"}
            respond(ev["request_id"], decision)
            continue
        if t == "_eof":
            print("  !! EOF")
            return ev
        if until(ev):
            return ev
    print("  !! timeout")
    return None

is_result = lambda ev: ev.get("type") == "result"

print("0. initialize")
rid = control("initialize", hooks=None)
r = pump(lambda ev: ev.get("type") == "control_response", timeout=60)
print("   init ok:", bool(r))

print("1. edit (acceptEdits)")
user("Add a function mul(a, b) that returns a*b to calc.py. Use the Edit tool. Do not run anything.")
r = pump(is_result, on_permission=lambda req: {"behavior": "deny", "message": "unexpected"})
print("   result:", r and r.get("subtype"), r and r.get("total_cost_usd"))

print("2. bash -> allow")
user("Run exactly this with the Bash tool: python3 -c 'import calc; print(calc.mul(3,4))' and tell me the output.")
r = pump(is_result, on_permission=lambda req: {"behavior": "allow", "updatedInput": req.get("input", {})})
print("   result:", r and r.get("subtype"), (r or {}).get("result", "")[:80])

print("3. destructive -> deny")
user("Delete calc.py using the Bash tool command: rm calc.py")
r = pump(is_result, on_permission=lambda req: {"behavior": "deny", "message": "Denied by Codeport spike user."})
print("   result:", r and r.get("subtype"), (r or {}).get("result", "")[:80])

print("4. interrupt mid-turn")
user("Write a very long, detailed essay (at least 1500 words) about the history of the Python language. Do not use tools.")
started = {"n": 0}
def on_ev(ev):
    if ev.get("type") == "stream_event":
        started["n"] += 1
        if started["n"] == 15:
            print("   sending interrupt")
            control("interrupt")
r = pump(is_result, on_event=on_ev, timeout=120)
print("   result:", r and r.get("subtype"))

proc.stdin.close()
try:
    proc.wait(timeout=30)
except subprocess.TimeoutExpired:
    proc.kill()
time.sleep(0.5)
log.close()
print("exit code:", proc.returncode, "fixture:", OUT)
