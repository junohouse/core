#!/usr/bin/env python3
"""A minimal adapter. Speaks the protocol and nothing else, so a test proves the
transport rather than a protocol stack."""
import json, sys

def out(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

out({"f": "hello", "protocol": 1, "name": "echo", "version": "1.0.0"})
out({"f": "present", "coord": 1, "nodes": [
    {"node": "n1", "name": "Test Lamp", "kind": "light", "model": "ECHO-1"}]})

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    frame = json.loads(line)
    kind = frame.get("f")
    if kind == "shutdown":
        break
    if kind == "command":
        # A real adapter would talk to a radio; this reports the state the command asked for,
        # which is what a radio's attribute report would eventually say anyway.
        on = frame.get("cmd") == "on"
        out({"f": "push", "coord": frame.get("coord", 0), "node": frame["node"],
             # HostCall is internally tagged: {"call": "notify", ...}, snake_case.
             "calls": [{"call": "notify", "proxy": 1,
                        "name": "power_changed", "args": {"on": on}}]})
        out({"f": "result", "token": frame.get("token", 0), "ok": True, "detail": ""})
    elif kind == "action":
        out({"f": "result", "token": frame.get("token", 0), "ok": True,
             "detail": "ran " + frame.get("action", "?")})
