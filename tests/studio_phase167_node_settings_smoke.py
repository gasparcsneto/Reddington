"""Phase 167: what a node has under its settings.

A note on a node (kept with the workflow, never read by a run), Retry On
Fail up to five attempts with up to five seconds between two of them, and
n8n's per-node settings carried by the converter. A real server; the API a
node calls is a local stand-in that hangs up as many times as it is told to.
"""
import json
import os
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step
from studio_phase76_webhook_options_smoke import post

CHECKS = 0
CALLS = {}
LOCK = threading.Lock()
KEY = "sk-" + "a1b2c3d4e5f6a7b8c9d0e1f2"


def check(condition, detail=None):
    global CHECKS
    CHECKS += 1
    assert condition, detail


class Flaky(BaseHTTPRequestHandler):
    """`/fail/<n>/<name>` hangs up on the first n calls for that name, without an answer, then answers 200."""

    def log_message(self, *args):
        return

    def do_GET(self):
        _, _, count, name = self.path.split("/")
        with LOCK:
            seen = CALLS.setdefault(name, [])
            seen.append(time.monotonic())
            failing = len(seen) <= int(count)
        if failing:
            # No answer at all: the node's request fails, which is what a retry is for.
            self.close_connection = True
            return
        body = json.dumps({"ok": True, "call": len(seen)}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def fetch(api, fails, name, **more):
    return {"id": "fetch", "kind": "http", **more,
            "http": {"method": "GET", "url": f"{api}/fail/{fails}/{name}", "allow_private_hosts": True, "timeout_ms": 5000}}


def ran(base, api, name, fails, **more):
    workflow = chain(f"p167-{name}", [fetch(api, fails, name, **more), {"id": "after", "kind": "set", "fields": {"after": True}}], schema=31)
    save(base, workflow)
    return run_to_end(base, workflow["id"], {}), CALLS.get(name, [])


def refused(base, workflow, word):
    status, text = post(base, "/api/workflows", {"workflow": workflow, "expected_revision": None})
    check(status in (400, 422) and word in text, (word, status, text[:300]))


def noted(extra, schema=31, identity="p167-bad"):
    return chain(identity, [{"id": "mark", "kind": "set", "fields": {"marked": True}, **extra}], schema=schema)


def notes(base):
    text = "Marks the order as seen.\nAsk Ana before changing: ORDERS_API_KEY is read from the environment."
    workflow = noted({"notes": text, "notes_in_flow": True}, identity="p167-noted")
    workflow["nodes"][0]["notes"] = "Run by hand, or by the nightly schedule."
    save(base, workflow)
    kept = call(base, "/api/workflows/p167-noted")
    nodes = {node["id"]: node for node in kept["workflow"]["nodes"]}
    check(nodes["mark"]["notes"] == text and nodes["mark"]["notes_in_flow"] is True, nodes["mark"])
    check(nodes["start"]["notes"].startswith("Run by hand") and "notes_in_flow" not in nodes["start"], nodes["start"])
    # A run does not read the note: its output is the node's own and nothing of the note.
    run = run_to_end(base, "p167-noted", {"order": 7})
    out = step(run, "mark")["output"]
    check(run["state"] == "succeeded" and out["marked"] is True and out["order"] == 7, run)
    check("Ana" not in json.dumps(run), "the note is in the run")
    # It travels with the export and comes back with the import.
    bundle = call(base, "/api/workflows/p167-noted/export")
    check(text in json.dumps(bundle, ensure_ascii=False).replace("\\n", "\n"), "the note is not in the export")
    # A workflow without notes is written as before.
    save(base, noted({}, schema=29, identity="p167-plain"))
    plain = json.dumps(call(base, "/api/workflows/p167-plain"))
    check('"notes"' not in plain and "notes_in_flow" not in plain, plain)

    refused(base, noted({"notes": text}, schema=30), "schema_version 31")
    refused(base, noted({"notes_in_flow": True}), "has none")
    refused(base, noted({"notes": "  \n "}), "characters")
    refused(base, noted({"notes": "x" * 2001}), "2000")
    refused(base, noted({"notes": "bell\u0007"}), "control character")
    refused(base, noted({"notes": 7}), "")
    for secret in (f"the key is {KEY}", "send Authorization: Basic abc", "use Bearer abc.def", "api_key=abc123"):
        refused(base, noted({"notes": secret}), "credential")
    save(base, noted({"notes": "é" * 2000}, identity="p167-long"))
    listed = json.dumps([call(base, "/api/workflows"), call(base, "/api/workflows/p167-noted")])
    check(KEY not in listed)


def retries(base, api):
    # Five attempts at most: four retries are saved, five are not; five seconds between two, not more.
    refused(base, noted({"retry": {"max_retries": 5, "backoff_ms": 10}}), "max_retries must be between 0 and 4")
    refused(base, noted({"retry": {"max_retries": 1, "backoff_ms": 5001}}), "backoff_ms must be between 0 and 5000")
    refused(base, noted({"retry": {"max_retries": 1, "backoff_ms": -1}}), "backoff_ms")
    save(base, noted({"retry": {"max_retries": 4, "backoff_ms": 5000}}, identity="p167-most"))

    # Fails four times and answers the fifth: the step is tried five times and the run goes on.
    run, calls = ran(base, api, "five", 4, retry={"max_retries": 4, "backoff_ms": 20})
    check(run["state"] == "succeeded" and len(calls) == 5, (run["state"], len(calls)))
    check(step(run, "fetch")["attempt"] == 5 and step(run, "after")["state"] == "succeeded", step(run, "fetch"))
    # Fails five times: the fifth failure is the last, a sixth attempt is not made.
    run, calls = ran(base, api, "six", 5, retry={"max_retries": 4, "backoff_ms": 20})
    check(run["state"] == "dead_letter" and len(calls) == 5, (run["state"], len(calls)))
    check(step(run, "fetch")["attempt"] == 5, step(run, "fetch"))
    # No retry asked for: one attempt.
    run, calls = ran(base, api, "once", 1, retry={"max_retries": 0, "backoff_ms": 0})
    check(run["state"] == "dead_letter" and len(calls) == 1, (run["state"], len(calls)))

    # The wait between two attempts is the one asked for: longer than the 250 ms that was the most before.
    run, calls = ran(base, api, "slow", 1, retry={"max_retries": 1, "backoff_ms": 1500})
    check(run["state"] == "succeeded" and len(calls) == 2, (run["state"], len(calls)))
    gap = calls[1] - calls[0]
    check(1.45 <= gap < 6.0, gap)
    run, calls = ran(base, api, "quick", 1, retry={"max_retries": 1, "backoff_ms": 0})
    check(run["state"] == "succeeded" and calls[1] - calls[0] < 1.4, calls)

    # On error: the run goes on after the last attempt failed.
    run, calls = ran(base, api, "carry", 9, retry={"max_retries": 2, "backoff_ms": 10}, on_error="continue")
    check(run["state"] == "succeeded" and len(calls) == 3 and step(run, "after")["state"] == "succeeded", (run["state"], len(calls)))


def converted(base):
    def n8n(kind, name, **extra):
        return {"name": name, "type": f"n8n-nodes-base.{kind}", "parameters": {}, **extra}

    assign = {"assignments": {"assignments": [{"name": "a", "value": "1", "type": "string"}]}}
    export = {"name": "Settings", "nodes": [
        n8n("manualTrigger", "Start", notes="Run by hand."),
        {**n8n("set", "Mark", notes="Marks the order.", notesInFlow=True, retryOnFail=True, maxTries=5,
               waitBetweenTries=2000, onError="continueRegularOutput"), "parameters": assign},
        {**n8n("set", "Tag", retryOnFail=True, continueOnFail=True, notes=f"key {KEY}"), "parameters": assign},
        {**n8n("set", "Loud", retryOnFail=True, maxTries=9, waitBetweenTries=60000, onError="continueErrorOutput",
               executeOnce=True), "parameters": assign}],
        "connections": {"Start": {"main": [[{"node": "Mark", "type": "main", "index": 0}]]},
                        "Mark": {"main": [[{"node": "Tag", "type": "main", "index": 0}]]},
                        "Tag": {"main": [[{"node": "Loud", "type": "main", "index": 0}]]}}}
    result = call(base, "/api/integrations/n8n/convert", method="POST", payload={"workflow": export})
    check(result["report"]["valid"] is True and result["workflow"]["schema_version"] == 31, result["report"])
    nodes = {node["id"]: node for node in result["workflow"]["nodes"]}
    check(nodes["start"]["notes"] == "Run by hand." and "retry" not in nodes["start"], nodes["start"])
    check(nodes["mark"]["notes"] == "Marks the order." and nodes["mark"]["notes_in_flow"] is True, nodes["mark"])
    check(nodes["mark"]["retry"] == {"max_retries": 4, "backoff_ms": 2000} and nodes["mark"]["on_error"] == "continue", nodes["mark"])
    check(nodes["tag"]["retry"] == {"max_retries": 2, "backoff_ms": 1000} and nodes["tag"]["on_error"] == "continue"
          and "notes" not in nodes["tag"], nodes["tag"])
    check(nodes["loud"]["retry"] == {"max_retries": 4, "backoff_ms": 5000} and "on_error" not in nodes["loud"], nodes["loud"])
    pending = json.dumps(result["report"]["pending"])
    for said in ("looks like it holds a credential and was left out", "asked for 9 tries 60000 ms apart",
                 "sent its errors to a second output", "Execute Once made this node run for the first item only"):
        check(said in pending, (said, pending))
    check(KEY not in json.dumps(result), "the credential of a note came through")
    # What was converted is saved and runs (a converted workflow is written to plan only; a person lets it run).
    workflow = {**result["workflow"], "id": "p167-converted", "name": "p167-converted", "permission_mode": "full_access"}
    save(base, workflow)
    run = run_to_end(base, "p167-converted", {})
    check(run["state"] == "succeeded", run)


def main():
    site = ThreadingHTTPServer(("127.0.0.1", 0), Flaky)
    threading.Thread(target=site.serve_forever, daemon=True).start()
    api = f"http://127.0.0.1:{site.server_address[1]}"
    saved = {name: os.environ.get(name) for name in ("REDDINGTON_AUTH_FILE", "REDDINGTON_ALLOW_LOCAL_WEB_EXTRACT")}
    os.environ.pop("REDDINGTON_AUTH_FILE", None)
    os.environ["REDDINGTON_ALLOW_LOCAL_WEB_EXTRACT"] = "1"
    try:
        with TemporaryDirectory() as tmp:
            database = Path(tmp) / "phase167.sqlite"
            with launch(test_binary(), database) as base:
                notes(base)
                retries(base, api)
                converted(base)
            stored = b"".join(path.read_bytes() for path in Path(tmp).iterdir() if path.name.startswith("phase167.sqlite"))
            check(KEY.encode() not in stored, "a credential-shaped note was stored")
    finally:
        site.shutdown()
        for name, value in saved.items():
            if value is None:
                os.environ.pop(name, None)
            else:
                os.environ[name] = value
    print(json.dumps({"studio_phase167_node_settings": "passed", "checks": CHECKS}))


if __name__ == "__main__":
    sys.exit(main())
