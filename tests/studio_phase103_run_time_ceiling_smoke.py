"""A run has a time ceiling: `limits.max_seconds`, or `REDDINGTON_RUN_MAX_SECONDS` for every run.

A run past its time is stopped wherever it stands: in the middle of a model
call (which is dropped), asleep in a wait node, or between two steps.
"""
import json
import os
import sqlite3
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase52_run_ceilings_smoke import call, chain, provider, save, step

TALKS_FOR = 12.0
DROPS = []
LOCK = threading.Lock()


class SlowModel(BaseHTTPRequestHandler):
    """An OpenAI-compatible model that writes one word every 0.2 s for `TALKS_FOR` seconds, and notes a caller who leaves."""

    def log_message(self, format, *args):
        return

    def do_POST(self):
        self.rfile.read(int(self.headers.get("Content-Length", "0")))
        began = time.monotonic()
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        try:
            while time.monotonic() - began < TALKS_FOR:
                frame = json.dumps({"choices": [{"delta": {"content": "word "}}]})
                self.wfile.write(f"data: {frame}\n\n".encode())
                self.wfile.flush()
                time.sleep(0.2)
            self.wfile.write(b"data: [DONE]\n\n")
            self.wfile.flush()
        except (BrokenPipeError, ConnectionResetError):
            with LOCK:
                DROPS.append(time.monotonic() - began)


def start(base, workflow_id):
    return call(base, "/api/runs", method="POST", status=202, payload={"workflow_id": workflow_id, "input": {}})["run_id"]


def ended(base, run_id, within):
    """Waits for the run to end. Answers with the run and how long that took from now."""
    began = time.monotonic()
    while time.monotonic() - began < within:
        run = call(base, f"/api/runs/{run_id}")
        if run["state"] in {"succeeded", "dead_letter", "cancelled"}:
            return run, time.monotonic() - began
        time.sleep(0.05)
    raise AssertionError(("run did not end in time", run_id, within, run))


def model_step(provider_id="p103"):
    return {"id": "ask", "kind": "llm", "retry": {"max_retries": 0, "backoff_ms": 10},
            "model": {"provider_id": provider_id, "prompt": "Talk for a long time."}}


WAIT = {"id": "pause", "kind": "wait", "wait_ms": 60_000}
AFTER = {"id": "after", "kind": "set", "fields": {"reached": True}}


def stopped_by_time(base, run, node):
    assert run["state"] == "dead_letter", run
    assert step(run, node)["failure"] == "run_limit_time" and step(run, node)["state"] == "dead_letter", run["steps"]
    assert step(run, "after")["state"] == "cancelled", run["steps"]
    view = call(base, f"/api/runs/{run['id']}/limits")
    assert view["stopped_by"] == "time", view
    return view


def a_model_call_in_progress_is_dropped(base):
    """The ceiling is 2 s and the model talks for 12: the run ends at the ceiling and the call is hung up on."""
    save(base, chain("p103-talk", [model_step(), AFTER], {"max_seconds": 2}))
    drops_before = len(DROPS)
    run, took = ended(base, start(base, "p103-talk"), within=9)
    # Two seconds, plus the check that runs once a second.
    assert 1.5 <= took <= 5.5, took
    view = stopped_by_time(base, run, "ask")
    assert view["limits"] == {"max_seconds": 2} and view["workflow_limits"] == {"max_seconds": 2}, view
    assert (run["finished_ms"] - run["created_ms"]) >= 2_000, run
    # The worker hung up on the model within moments, not when the model was done.
    deadline = time.monotonic() + 4
    while len(DROPS) == drops_before and time.monotonic() < deadline:
        time.sleep(0.05)
    assert len(DROPS) == drops_before + 1 and DROPS[-1] < 7, DROPS
    # What the dropped call had cost is on the run's record all the same, once the worker let go of it.
    deadline = time.monotonic() + 4
    while view["spent"]["model_calls"] == 0 and time.monotonic() < deadline:
        time.sleep(0.1)
        view = call(base, f"/api/runs/{run['id']}/limits")
    assert view["spent"]["model_calls"] == 1 and view["spent"]["completion_tokens"] > 0, view
    assert view["spent"]["prompt_tokens"] > 0, view


def a_run_that_waits_is_stopped(base):
    save(base, chain("p103-recover", [{"id": "noted", "kind": "set", "fields": {"noted": True}}]))
    patient = chain("p103-wait", [WAIT, AFTER], {"max_seconds": 1})
    patient["error_workflow_id"] = "p103-recover"
    save(base, patient)
    run, took = ended(base, start(base, "p103-wait"), within=6)
    assert 0.8 <= took <= 4.0, took
    stopped_by_time(base, run, "pause")
    # The stopped run is in the dead-letter queue and its error workflow ran, as for any failed run.
    failed = [entry for entry in call(base, "/api/dlq")["entries"] if entry["run_id"] == run["id"]]
    assert len(failed) == 1 and failed[0]["failed_node_id"] == "pause", failed
    deadline = time.monotonic() + 10
    recovered = []
    while not recovered and time.monotonic() < deadline:
        recovered = call(base, "/api/workflows/p103-recover/runs")
        time.sleep(0.1)
    assert len(recovered) == 1, recovered


def within_its_time_nothing_changes(base):
    save(base, chain("p103-quick", [AFTER], {"max_seconds": 30, "max_steps": 9}))
    run, _ = ended(base, start(base, "p103-quick"), within=10)
    assert run["state"] == "succeeded" and step(run, "after")["output"]["reached"] is True, run
    view = call(base, f"/api/runs/{run['id']}/limits")
    assert view["limits"] == {"max_steps": 9, "max_seconds": 30} and "stopped_by" not in view, view
    # Long after it ended, the finished run is still what it was.
    time.sleep(1.5)
    assert call(base, f"/api/runs/{run['id']}")["state"] == "succeeded"
    # A ceiling outside its range is refused when the workflow is saved.
    for bad, status in (({"max_seconds": 0}, 400), ({"max_seconds": 604_801}, 400), ({"max_seconds": 2.5}, 422)):
        save(base, chain("p103-bad", [AFTER], bad), status=status)
    health = call(base, "/api/system/health")["protection"]
    assert health["run_limits"] == {"max_tokens": None, "max_cost_cents": None, "max_steps": None, "max_seconds": None}, health
    assert health["counters"]["runs_stopped_by_limit"] >= 2, health["counters"]


def n8n_timeout_is_carried_over(base):
    export = {"name": "Timed in n8n", "settings": {"executionTimeout": 90},
              "nodes": [{"name": "Start", "type": "n8n-nodes-base.manualTrigger", "parameters": {}},
                        {"name": "Tag", "type": "n8n-nodes-base.set", "parameters": {
                            "assignments": {"assignments": [{"name": "stage", "value": "new", "type": "string"}]}}}],
              "connections": {"Start": {"main": [[{"node": "Tag", "type": "main", "index": 0}]]}}}
    converted = call(base, "/api/integrations/n8n/convert", method="POST", payload={"workflow": export})
    assert converted["workflow"]["limits"] == {"max_seconds": 90} and converted["report"]["valid"] is True, converted
    export["settings"] = {"executionTimeout": -1}
    converted = call(base, "/api/integrations/n8n/convert", method="POST", payload={"workflow": export})
    assert "limits" not in converted["workflow"], converted["workflow"]
    export["settings"] = {"executionTimeout": 9_000_000}
    converted = call(base, "/api/integrations/n8n/convert", method="POST", payload={"workflow": export})
    assert converted["workflow"]["limits"] == {"max_seconds": 604_800}, converted["workflow"]
    assert any(item["type"] == "executionTimeout" for item in converted["report"]["pending"]), converted["report"]


def instance_ceiling(binary, tmp, model_url):
    """`REDDINGTON_RUN_MAX_SECONDS` holds for every workflow; a workflow can lower it and not raise it."""
    os.environ["REDDINGTON_RUN_MAX_SECONDS"] = "1"
    try:
        with launch(binary, Path(tmp) / "instance.sqlite") as base:
            save(base, chain("p103-plain", [WAIT, AFTER]))
            save(base, chain("p103-raised", [WAIT, AFTER], {"max_seconds": 600}))
            for workflow_id, own in (("p103-plain", {}), ("p103-raised", {"max_seconds": 600})):
                run, took = ended(base, start(base, workflow_id), within=6)
                assert took <= 4.0, (workflow_id, took)
                view = stopped_by_time(base, run, "pause")
                assert view["limits"] == {"max_seconds": 1} and view["workflow_limits"] == own, view
                assert view["instance_limits"] == {"max_seconds": 1}, view
            assert call(base, "/api/system/health")["protection"]["run_limits"]["max_seconds"] == 1
        for bad in ("0", "604801", "soon"):
            os.environ["REDDINGTON_RUN_MAX_SECONDS"] = bad
            environment = {**os.environ, "REDDINGTON_ADDR": "127.0.0.1:0", "REDDINGTON_DB": str(Path(tmp) / "bad.sqlite")}
            refused = subprocess.run([str(binary)], env=environment, capture_output=True, text=True, timeout=20)
            assert refused.returncode != 0 and "REDDINGTON_RUN_MAX_SECONDS" in refused.stderr + refused.stdout, (bad, refused)
    finally:
        os.environ.pop("REDDINGTON_RUN_MAX_SECONDS", None)


def separate_worker(binary, tmp, model_url):
    """With the worker in its own process, the call in progress is dropped there."""
    database = Path(tmp) / "apart.sqlite"
    with launch(binary, database, worker_mode="external") as base:
        provider(base, "p103", model_url)
        save(base, chain("p103-talk", [model_step(), AFTER], {"max_seconds": 2}))
        with launch(binary, database, command=("worker",), worker_mode="external"):
            drops_before = len(DROPS)
            run, took = ended(base, start(base, "p103-talk"), within=9)
            assert took <= 5.5, took
            stopped_by_time(base, run, "ask")
            deadline = time.monotonic() + 4
            while len(DROPS) == drops_before and time.monotonic() < deadline:
                time.sleep(0.05)
            assert len(DROPS) == drops_before + 1 and DROPS[-1] < 7, DROPS


def headless_run(binary, tmp):
    """`reddington run` has no server: the ceiling holds there too, and the exit code says the run failed."""
    document = Path(tmp) / "patient.json"
    document.write_text(json.dumps(chain("p103-cli", [WAIT, AFTER], {"max_seconds": 1})))
    began = time.monotonic()
    done = subprocess.run([str(binary), "run", "--workflow", str(document), "--timeout", "30"], capture_output=True, text=True,
                          timeout=60, env={**os.environ, "REDDINGTON_DB": str(Path(tmp) / "cli.sqlite")})
    assert done.returncode == 1, (done.returncode, done.stdout[-600:], done.stderr[-600:])
    assert time.monotonic() - began < 8, time.monotonic() - began
    run = json.loads(done.stdout)
    assert run["state"] == "dead_letter" and step(run, "pause")["failure"] == "run_limit_time", run


def main():
    peer = ThreadingHTTPServer(("127.0.0.1", 0), SlowModel)
    threading.Thread(target=peer.serve_forever, daemon=True).start()
    model_url = f"http://127.0.0.1:{peer.server_address[1]}"
    binary = test_binary()
    os.environ.pop("REDDINGTON_RUN_MAX_SECONDS", None)
    try:
        with TemporaryDirectory() as tmp:
            database = Path(tmp) / "time.sqlite"
            with launch(binary, database) as base:
                provider(base, "p103", model_url)
                a_model_call_in_progress_is_dropped(base)
                a_run_that_waits_is_stopped(base)
                within_its_time_nothing_changes(base)
                n8n_timeout_is_carried_over(base)
            assert sqlite3.connect(database).execute("pragma user_version").fetchone()[0] == 66
            instance_ceiling(binary, tmp, model_url)
            separate_worker(binary, tmp, model_url)
            headless_run(binary, tmp)
    finally:
        peer.shutdown()
    print(json.dumps({"studio_phase103_run_time_ceiling": "passed", "calls_dropped": len(DROPS)}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
