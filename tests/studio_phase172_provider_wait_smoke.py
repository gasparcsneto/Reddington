"""A step whose model provider says "not now" is tried again when the provider said to.

A provider that answers 429 or 503 and names a wait (`Retry-After` as seconds
or as a date, or `retry-after-ms`) is not asked again before that time: the
step's retry waits for it, in whole seconds rounded up, five minutes at most,
and never less than the node's own delay. Without such a line the retry keeps
its own short delay. The run's events say when each retry is due.
"""
import email.utils
import http.client
import json
import os
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.parse import urlparse

from server_harness import launch, test_binary
from studio_phase52_run_ceilings_smoke import call, chain, save, step

CHECKS = 0
LOCK = threading.Lock()
CALLS = {}
ASKED_UNTIL = {}
# Made at run time: no key-shaped text is kept in the repository.
PRIVATE = "sk-" + os.urandom(16).hex()
REPLY = "It is done."
FOREVER = 10**9


def check(condition, detail=None):
    global CHECKS
    assert condition, detail
    CHECKS += 1


def dated(tag):
    """Asks to wait until a date three seconds on, and notes which."""
    until = int(time.time()) + 3
    ASKED_UNTIL[tag] = until
    return {"Retry-After": email.utils.formatdate(until, usegmt=True)}


# For each word in a prompt: how many calls are refused, the status, and the headers of the refusal.
SCRIPT = {
    "P172-TWO": (1, 429, lambda: {"Retry-After": "2"}),
    "P172-PLAIN": (1, 429, lambda: {}),
    "P172-MILLIS": (1, 503, lambda: {"retry-after-ms": "1500", "Retry-After": "60"}),
    "P172-DATE": (1, 429, lambda: dated("P172-DATE")),
    "P172-BROKEN": (1, 500, lambda: {"Retry-After": "30"}),
    "P172-DENIED": (1, 403, lambda: {"Retry-After": "30"}),
    "P172-NONSENSE": (1, 429, lambda: {"Retry-After": "soon"}),
    "P172-PAST": (1, 429, lambda: {"Retry-After": email.utils.formatdate(time.time() - 60, usegmt=True)}),
    "P172-OWN": (1, 429, lambda: {"Retry-After": "1"}),
    "P172-LONG": (FOREVER, 429, lambda: {"Retry-After": "3600"}),
    "P172-ALWAYS": (FOREVER, 429, lambda: {"Retry-After": "1"}),
    "P172-ONCE": (FOREVER, 429, lambda: {"Retry-After": "1"}),
    "P172-CEILING": (FOREVER, 429, lambda: {"Retry-After": "30"}),
    "P172-ROUTED": (FOREVER, 429, lambda: {"Retry-After": "30"}),
}


class Throttling(BaseHTTPRequestHandler):
    """An OpenAI-compatible model that refuses the first calls of a prompt as `SCRIPT` says."""

    def log_message(self, format, *args):
        return

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers.get("Content-Length", "0"))) or b"{}")
        prompt = json.dumps(request.get("messages", []))
        tag = next((word for word in SCRIPT if word in prompt), None)
        # The same model under a second address, where nothing is refused.
        calm = self.path.startswith("/calm/")
        with LOCK:
            seen = CALLS.setdefault(f"calm {tag}" if calm else tag, [])
            earlier = len(seen)
            seen.append((time.monotonic(), time.time()))
        refused, status, headers = SCRIPT.get(tag, (0, 0, dict))
        if earlier < refused and not calm:
            raw = json.dumps({"error": {"message": f"slow down, {PRIVATE}"}}).encode()
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(raw)))
            for name, value in headers().items():
                self.send_header(name, value)
            self.end_headers()
            self.wfile.write(raw)
            return
        if request.get("stream"):
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            for part in ("It is ", "done."):
                frame = json.dumps({"choices": [{"delta": {"content": part}}]})
                self.wfile.write(f"data: {frame}\n\n".encode())
            self.wfile.write(b"data: [DONE]\n\n")
            return
        raw = json.dumps({"choices": [{"message": {"content": REPLY}}]}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)


def calls(tag):
    with LOCK:
        return list(CALLS.get(tag, []))


def gaps(tag):
    seen = [at for at, _ in calls(tag)]
    return [later - earlier for earlier, later in zip(seen, seen[1:])]


def ask(**more):
    return {"id": "ask", "kind": "llm", "model": {"provider_id": "p172-model", "prompt": "{{input.prompt}}"}, **more}


def start(base, workflow_id, tag):
    return call(base, "/api/runs", method="POST", status=202,
                payload={"workflow_id": workflow_id, "input": {"prompt": f"Do it. {tag}"}})["run_id"]


def ended(base, run_id, within):
    began = time.monotonic()
    while time.monotonic() - began < within:
        run = call(base, f"/api/runs/{run_id}")
        if run["state"] in {"succeeded", "dead_letter", "cancelled"}:
            return run
        time.sleep(0.05)
    raise AssertionError(("run did not end in time", run_id, within, run))


def waiting(base, run_id, within=5):
    """The run while its step waits to be tried again."""
    began = time.monotonic()
    while time.monotonic() - began < within:
        run = call(base, f"/api/runs/{run_id}")
        if step(run, "ask")["failure"]:
            return run
        time.sleep(0.02)
    raise AssertionError(("the step never waited for a retry", run_id, run))


def retries(base, run_id):
    """For each retry of the run: how long after the failure the step is due again, in milliseconds."""
    events = call(base, f"/api/runs/{run_id}/events")
    return [event["wake_ms"] - event["time_ms"] for event in events if event["kind"] == "step.retry_scheduled"]


def live(base, run_id, until, within=6):
    """The run's live events, read as the Studio reads them, up to the first of type `until`."""
    target = urlparse(base)
    connection = http.client.HTTPConnection(target.hostname, target.port, timeout=within)
    seen = []
    try:
        connection.request("GET", f"/api/runs/{run_id}/events", headers={"Accept": "text/event-stream"})
        response = connection.getresponse()
        check(response.status == 200, response.status)
        deadline = time.monotonic() + within
        while time.monotonic() < deadline:
            line = response.fp.readline()
            if not line:
                break
            if line.startswith(b"data: "):
                seen.append(json.loads(line[6:]))
                if seen[-1].get("type") == until:
                    break
    except TimeoutError:
        pass
    finally:
        connection.close()
    return seen


def nothing_private(base, run_id):
    told = json.dumps([call(base, f"/api/runs/{run_id}"), call(base, f"/api/runs/{run_id}/events")])
    check(PRIVATE not in told, told[:600])


def succeeds_after(base, tag, due_ms, at_least, at_most, node=None):
    """One refusal, then an answer: the second call came `at_least` seconds after the first."""
    workflow_id = tag.lower()
    save(base, chain(workflow_id, [node or ask()]))
    run_id = start(base, workflow_id, tag)
    run = ended(base, run_id, within=at_most + 15)
    check(run["state"] == "succeeded" and run["output"]["ask"]["reply"] == REPLY, run)
    check(step(run, "ask")["attempt"] == 2 and step(run, "ask")["failure"] is None, run["steps"])
    check(len(calls(tag)) == 2, calls(tag))
    check(retries(base, run_id) == [due_ms], retries(base, run_id))
    check(at_least <= gaps(tag)[0] <= at_most, gaps(tag))
    nothing_private(base, run_id)
    return run


def the_wait_asked_is_kept(base):
    workflow_id = "p172-two"
    save(base, chain(workflow_id, [ask()]))
    run_id = start(base, workflow_id, "P172-TWO")
    # While it waits, the step says why, and the run's events say until when.
    held = waiting(base, run_id)
    check(held["state"] in {"running", "queued"}, held["state"])
    check(step(held, "ask")["failure"] == "transient: the provider asked for 2 s before another call", held["steps"])
    check(step(held, "ask")["state"] == "ready" and step(held, "ask")["attempt"] == 1, held["steps"])
    check(retries(base, run_id) == [2000], retries(base, run_id))
    check(len(calls("P172-TWO")) == 1, calls("P172-TWO"))
    # The live events the Studio draws from say it too, on the retry and on nothing else.
    drawn = live(base, run_id, "node_retried")
    check(drawn and drawn[-1]["type"] == "node_retried" and drawn[-1]["node_id"] == "ask", drawn)
    check(drawn[-1]["wake_ms"] - drawn[-1]["time_ms"] == 2000, drawn[-1])
    check(all("wake_ms" not in event for event in drawn[:-1]) and len(drawn) > 1, drawn)
    run = ended(base, run_id, within=20)
    check(run["state"] == "succeeded" and run["output"]["ask"]["reply"] == REPLY, run)
    check(step(run, "ask")["attempt"] == 2 and step(run, "ask")["failure"] is None, run["steps"])
    check(len(calls("P172-TWO")) == 2 and 2.0 <= gaps("P172-TWO")[0] <= 4.5, gaps("P172-TWO"))
    nothing_private(base, run_id)


def other_ways_of_asking(base):
    # Milliseconds, which win over the seconds beside them, rounded up to a whole second.
    succeeds_after(base, "P172-MILLIS", due_ms=2000, at_least=2.0, at_most=4.5)
    # A date: the second call is not made before it.
    workflow_id = "p172-date"
    save(base, chain(workflow_id, [ask()]))
    run_id = start(base, workflow_id, "P172-DATE")
    run = ended(base, run_id, within=25)
    check(run["state"] == "succeeded" and step(run, "ask")["attempt"] == 2, run)
    (_, first), (_, second) = calls("P172-DATE")
    until = ASKED_UNTIL["P172-DATE"]
    check(second >= until and second - until <= 3.0, (first, second, until))
    check(retries(base, run_id)[0] in {2000, 3000}, retries(base, run_id))


def a_refusal_that_names_no_wait_keeps_the_short_delay(base):
    # The control: the same refusal without the line is tried again a tenth of a second later.
    succeeds_after(base, "P172-PLAIN", due_ms=100, at_least=0.1, at_most=1.5)
    # Only 429 and 503 are believed: a failing or forbidding answer that names a wait is not.
    succeeds_after(base, "P172-BROKEN", due_ms=100, at_least=0.1, at_most=1.5)
    succeeds_after(base, "P172-DENIED", due_ms=100, at_least=0.1, at_most=1.5)
    # A line that cannot be read, or a date already past, asks for nothing.
    succeeds_after(base, "P172-NONSENSE", due_ms=100, at_least=0.1, at_most=1.5)
    succeeds_after(base, "P172-PAST", due_ms=100, at_least=0.1, at_most=1.5)


def the_nodes_own_delay_is_not_shortened(base):
    slow = ask(retry={"max_retries": 1, "backoff_ms": 3000})
    succeeds_after(base, "P172-OWN", due_ms=3000, at_least=3.0, at_most=5.5, node=slow)


def a_long_wait_is_five_minutes_and_the_run_can_be_cancelled(base):
    workflow_id = "p172-long"
    save(base, chain(workflow_id, [ask()]))
    run_id = start(base, workflow_id, "P172-LONG")
    held = waiting(base, run_id)
    check(step(held, "ask")["failure"] == "transient: the provider asked for 3600 s before another call", held["steps"])
    check(retries(base, run_id) == [300_000], retries(base, run_id))
    cancelled = call(base, f"/api/runs/{run_id}/cancel", method="POST", payload={})
    check(cancelled["state"] == "cancelled", cancelled)
    time.sleep(0.6)
    check(len(calls("P172-LONG")) == 1, calls("P172-LONG"))
    check(call(base, f"/api/runs/{run_id}")["state"] == "cancelled")


def a_provider_that_never_lets_up(base):
    # Three attempts, each after the second asked, and then the step has failed.
    workflow_id = "p172-always"
    save(base, chain(workflow_id, [ask()]))
    run_id = start(base, workflow_id, "P172-ALWAYS")
    run = ended(base, run_id, within=25)
    check(run["state"] == "dead_letter", run)
    check(step(run, "ask")["attempt"] == 3 and step(run, "ask")["state"] == "dead_letter", run["steps"])
    check(step(run, "ask")["failure"] == "transient: the provider asked for 1 s before another call", run["steps"])
    check(len(calls("P172-ALWAYS")) == 3, calls("P172-ALWAYS"))
    check(all(1.0 <= gap <= 3.5 for gap in gaps("P172-ALWAYS")), gaps("P172-ALWAYS"))
    check(retries(base, run_id) == [1000, 1000], retries(base, run_id))
    nothing_private(base, run_id)
    # A node told not to retry is not retried because a provider asked for time.
    workflow_id = "p172-once"
    save(base, chain(workflow_id, [ask(retry={"max_retries": 0, "backoff_ms": 0})]))
    run_id = start(base, workflow_id, "P172-ONCE")
    run = ended(base, run_id, within=10)
    check(run["state"] == "dead_letter" and step(run, "ask")["attempt"] == 1, run)
    check(len(calls("P172-ONCE")) == 1 and retries(base, run_id) == [], (calls("P172-ONCE"), retries(base, run_id)))


def the_runs_time_ceiling_still_ends_it(base):
    # Thirty seconds asked, two allowed to the run: the run is over at its ceiling.
    workflow_id = "p172-ceiling"
    after = {"id": "after", "kind": "set", "fields": {"after": True}}
    save(base, chain(workflow_id, [ask(), after], {"max_seconds": 2}))
    began = time.monotonic()
    run_id = start(base, workflow_id, "P172-CEILING")
    run = ended(base, run_id, within=12)
    took = time.monotonic() - began
    check(run["state"] == "dead_letter" and 1.5 <= took <= 8.0, (run["state"], took))
    check(step(run, "ask")["failure"] == "run_limit_time", run["steps"])
    check(call(base, f"/api/runs/{run_id}/limits")["stopped_by"] == "time")
    check(len(calls("P172-CEILING")) == 1, calls("P172-CEILING"))


def a_router_does_not_wait_for_a_provider_that_asks_to(base, peer_url):
    # Thirty seconds asked by the first provider of the chain: the next one is asked at once.
    call(base, "/api/model-providers", method="POST", status=201, payload={
        "id": "p172-calm", "name": "Phase 172 calm model", "kind": "openai_compatible",
        "classification": "standard", "locality": "local", "model_id": "stand-in",
        "base_url": f"{peer_url}/calm/v1", "enabled": True})
    route = {"id": "route", "kind": "router", "router": {
        "strategy": "fallback_chain", "fallback_on_refusal": True,
        "provider_chain": ["p172-model", "p172-calm"], "default_provider_id": "p172-model",
        "prompt": "{{input.prompt}}", "rules": []}}
    save(base, chain("p172-routed", [route]))
    began = time.monotonic()
    run_id = start(base, "p172-routed", "P172-ROUTED")
    run = ended(base, run_id, within=15)
    took = time.monotonic() - began
    check(run["state"] == "succeeded" and took <= 6.0, (run["state"], took))
    routed = step(run, "route")["output"]
    routed = routed if "attempts" in routed else next(value for value in routed.values() if isinstance(value, dict) and "attempts" in value)
    check(routed["routed_to"] == "p172-calm", routed)
    # The provider that asked for time reads as it did before this phase: tried once, and passed over.
    check([attempt["status"] for attempt in routed["attempts"]] == ["timeout", "ok"], routed["attempts"])
    check(len(calls("P172-ROUTED")) == 1 and len(calls("calm P172-ROUTED")) == 1, (calls("P172-ROUTED"), calls("calm P172-ROUTED")))
    check(retries(base, run_id) == [], retries(base, run_id))
    nothing_private(base, run_id)


def main():
    peer = ThreadingHTTPServer(("127.0.0.1", 0), Throttling)
    threading.Thread(target=peer.serve_forever, daemon=True).start()
    peer_url = f"http://127.0.0.1:{peer.server_address[1]}"
    binary = test_binary()
    try:
        with TemporaryDirectory() as tmp:
            with launch(binary, Path(tmp) / "wait.sqlite") as base:
                call(base, "/api/model-providers", method="POST", status=201, payload={
                    "id": "p172-model", "name": "Phase 172 model", "kind": "openai_compatible",
                    "classification": "standard", "locality": "local", "model_id": "stand-in",
                    "base_url": f"{peer_url}/v1", "enabled": True})
                the_wait_asked_is_kept(base)
                other_ways_of_asking(base)
                a_refusal_that_names_no_wait_keeps_the_short_delay(base)
                the_nodes_own_delay_is_not_shortened(base)
                a_long_wait_is_five_minutes_and_the_run_can_be_cancelled(base)
                a_provider_that_never_lets_up(base)
                the_runs_time_ceiling_still_ends_it(base)
                a_router_does_not_wait_for_a_provider_that_asks_to(base, peer_url)
    finally:
        peer.shutdown()
    print(f"phase 172 provider wait smoke passed ({CHECKS} checks)")


if __name__ == "__main__":
    sys.exit(main())
