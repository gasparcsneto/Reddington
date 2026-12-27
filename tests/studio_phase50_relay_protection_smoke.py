"""Operational protection of the worker-to-server token relay, with real
processes: a frozen worker that is overtaken, a killed worker, a stopping
worker, a model faster than the relay, retention while idle and after a
restart, chat through a worker process, and a mixed worker setup."""

import json
import os
import signal
import sqlite3
import subprocess
import sys
import threading
import time
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase36_streaming_cancel_smoke import named, sse
from studio_phase44_streaming_nodes_smoke import call, flow, provider, start

MODELS = {
    # name: (chunks, bytes per chunk, seconds between chunks)
    "fast-model": (3, 6, 0.0),
    "steady-model": (40, 6, 0.05),
    "medium-model": (120, 6, 0.05),
    "slow-model": (400, 6, 0.05),
    "burst-model": (300, 100, 0.0),
}


def chunks(model):
    count, size, _ = MODELS[model]
    return [f"t{index:04d}".ljust(size - 1, "x") + " " for index in range(count)]


def answer(model):
    return "".join(chunks(model))


class Handler(BaseHTTPRequestHandler):
    """An OpenAI-compatible endpoint whose models answer at different speeds."""

    def log_message(self, format, *args):
        return

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers.get("Content-Length", "0"))) or b"{}")
        model = str(request.get("model", ""))
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        try:
            for chunk in chunks(model):
                frame = json.dumps({"choices": [{"delta": {"content": chunk}}]})
                self.wfile.write(f"data: {frame}\n\n".encode())
                self.wfile.flush()
                if MODELS[model][2]:
                    time.sleep(MODELS[model][2])
            self.wfile.write(b"data: [DONE]\n\n")
            self.wfile.flush()
        except (BrokenPipeError, ConnectionResetError):
            pass


def llm(model):
    return {"id": "ask", "kind": "llm", "model": {"provider_id": model, "prompt": "Say hello"}}


@contextmanager
def environment(**values):
    previous = {name: os.environ.get(name) for name in values}
    os.environ.update({name: str(value) for name, value in values.items()})
    try:
        yield
    finally:
        for name, value in previous.items():
            if value is None:
                os.environ.pop(name, None)
            else:
                os.environ[name] = value


class Watch(threading.Thread):
    """Reads one run's token stream in the background, keeping every event."""

    def __init__(self, base, run_id):
        super().__init__(daemon=True)
        self.base, self.run_id, self.events, self.ended_at = base, run_id, [], None
        self.start()

    def run(self):
        try:
            sse(self.base, f"/api/runs/{self.run_id}/tokens/stream", on_event=lambda name, data: self.events.append((name, data, time.monotonic())))
        finally:
            self.ended_at = time.monotonic()

    def count(self, name):
        return sum(1 for event, _, _ in list(self.events) if event == name)

    def wait_for(self, name, count, timeout):
        deadline = time.monotonic() + timeout
        while self.count(name) < count and time.monotonic() < deadline:
            time.sleep(0.05)
        assert self.count(name) >= count, (name, count, [event for event, _, _ in self.events][-12:])

    def end(self, timeout):
        self.join(timeout)
        assert not self.is_alive(), "the token stream did not end"
        return [data for name, data, _ in self.events if name == "end"][0]["state"]


def query(database, sql, *parameters):
    with sqlite3.connect(database, timeout=10) as connection:
        return connection.execute(sql, parameters).fetchall()


def health(base):
    return call(base, "/api/system/health")["protection"]


def freeze(pid, database):
    """Stops a worker process where it holds no write lock on the database.
    A process stopped in the middle of a write keeps the lock until it is
    woken, and nothing else can write meanwhile (a worker that starts then
    gives up after three seconds with "database is locked"). That is how
    SQLite works, and not what this test is about: when the stop lands
    there, the worker is let go for a moment and stopped again."""
    for _ in range(200):
        os.kill(pid, signal.SIGSTOP)
        probe = sqlite3.connect(database, timeout=1, isolation_level=None)
        try:
            probe.execute("BEGIN IMMEDIATE")
            probe.execute("ROLLBACK")
            return
        except sqlite3.OperationalError:
            os.kill(pid, signal.SIGCONT)
            time.sleep(0.01)
        finally:
            probe.close()
    raise AssertionError("the worker never stopped outside a write")


def overtaken_worker(binary, database, base):
    """A worker freezes mid-answer, is declared dead and replaced, then wakes
    up and tries to go on. Nothing it sends reaches the attempt that replaced it."""
    full = answer("medium-model")
    with launch(binary, database, command=("worker",), worker_mode="external", include_pid=True) as (_, frozen):
        run_id = start(base, "p50-medium")
        watch = Watch(base, run_id)
        watch.wait_for("token", 3, timeout=15)
        freeze(frozen, database)
        try:
            with launch(binary, database, command=("worker",), worker_mode="external"):
                # The second worker takes the step once the first is silent for long enough.
                watch.wait_for("node_begin", 2, timeout=40)
                watch.wait_for("token", watch.count("token") + 3, timeout=15)
                refused_before = health(base)["relay"]["rows_refused_stale"]
                os.kill(frozen, signal.SIGCONT)
                assert watch.end(timeout=40) == "succeeded", call(base, f"/api/runs/{run_id}")
                deadline = time.monotonic() + 10
                while health(base)["relay"]["rows_refused_stale"] == refused_before and time.monotonic() < deadline:
                    time.sleep(0.2)
        finally:
            os.kill(frozen, signal.SIGCONT)
    begins = [data["attempt"] for name, data, _ in watch.events if name == "node_begin"]
    assert len(begins) == 2 and begins[0] < begins[1], begins
    second = [index for index, (name, _, _) in enumerate(watch.events) if name == "node_begin"][1]
    after = "".join(data["delta"] for name, data, _ in watch.events[second:] if name == "token")
    assert after == full, ("text of the overtaken attempt reached the new one", len(after), len(full), after[:120])
    view = call(base, f"/api/runs/{run_id}")
    assert view["output"]["ask"]["reply"] == full if isinstance(view["output"]["ask"], dict) and "reply" in view["output"]["ask"] else full in json.dumps(view["output"]["ask"]), view["output"]
    refused = health(base)["relay"]["rows_refused_stale"]
    assert refused > refused_before, ("the woken worker's rows were not refused", refused_before, refused)
    epochs = query(database, "SELECT id, epoch, kind FROM run_token_chunks WHERE run_id=? ORDER BY id", run_id)
    new_epoch = max(epoch for _, epoch, _ in epochs)
    takeover = min(row_id for row_id, epoch, _ in epochs if epoch == new_epoch)
    assert all(epoch == new_epoch for row_id, epoch, _ in epochs if row_id > takeover), epochs
    return {"attempts": begins, "stale_rows_refused": refused - refused_before}


def killed_worker(binary, database, base):
    """A worker is killed mid-answer and never says its attempt ended. The
    stream of the cancelled run still ends, within a bounded wait."""
    with launch(binary, database, command=("worker",), worker_mode="external", include_pid=True) as (_, pid):
        run_id = start(base, "p50-slow")
        watch = Watch(base, run_id)
        watch.wait_for("token", 3, timeout=15)
        os.kill(pid, signal.SIGKILL)
        time.sleep(0.3)
        cancelled_at = time.monotonic()
        call(base, f"/api/runs/{run_id}/cancel", method="POST", payload={})
        assert watch.end(timeout=10) == "cancelled"
        waited = watch.ended_at - cancelled_at
    assert waited < 6.0, ("the stream waited too long for a dead worker", waited)
    kinds = {kind for (kind,) in query(database, "SELECT kind FROM run_token_chunks WHERE run_id=?", run_id)}
    assert "begin" in kinds and not kinds & {"done", "abandon"}, kinds
    return {"stream_end_after_cancel_s": round(waited, 2)}


def stopping_worker(binary, database, base):
    """A worker asked to stop mid-answer hands over what it streamed and marks
    its attempt abandoned before it exits."""
    with launch(binary, database, command=("worker",), worker_mode="external"):
        run_id = start(base, "p50-slow")
        watch = Watch(base, run_id)
        watch.wait_for("token", 3, timeout=15)
    kinds = [kind for (kind,) in query(database, "SELECT kind FROM run_token_chunks WHERE run_id=? ORDER BY id", run_id)]
    assert kinds[0] == "begin" and kinds[-1] == "abandon", kinds
    call(base, f"/api/runs/{run_id}/cancel", method="POST", payload={})
    assert watch.end(timeout=10) == "cancelled"
    return {"rows": len(kinds)}


def faster_than_the_relay(binary, database, base):
    """A model answers faster than a small relay queue can carry. The preview
    is cut short and says so; the stored output is complete."""
    full = answer("burst-model")
    with environment(REDDINGTON_STREAM_QUEUE_BYTES=4096, REDDINGTON_STREAM_QUEUE_EVENTS=16):
        with launch(binary, database, command=("worker",), worker_mode="external"):
            dropped_before = health(base)["counters"]["preview_bytes_dropped"]
            run_id = start(base, "p50-burst")
            watch = Watch(base, run_id)
            assert watch.end(timeout=30) == "succeeded", call(base, f"/api/runs/{run_id}")
    gaps = [data for name, data, _ in watch.events if name == "gap"]
    assert gaps and all(gap["node_id"] == "ask" for gap in gaps), [name for name, _, _ in watch.events]
    dropped = sum(gap["dropped_bytes"] for gap in gaps)
    preview = "".join(data["delta"] for name, data, _ in watch.events if name == "token")
    assert dropped > 0 and len(preview) + dropped == len(full), (len(preview), dropped, len(full))
    assert full in json.dumps(call(base, f"/api/runs/{run_id}")["output"]["ask"]), "the stored output lost text"
    assert health(base)["counters"]["preview_bytes_dropped"] - dropped_before == dropped
    return {"answer_bytes": len(full), "preview_bytes": len(preview), "dropped_bytes": dropped}


def chat_through_a_worker(binary, database, base):
    """Workflow-mode chat shows the text as a worker process produces it."""
    full = answer("steady-model")
    with launch(binary, database, command=("worker",), worker_mode="external"):
        thread = call(base, "/api/chat/sessions", method="POST", status=201, payload={
            "title": "External worker", "mode": "workflow", "workflow_id": "p50-steady"})
        events = sse(base, f"/api/chat/sessions/{thread['id']}/messages/stream", {"content": "go"})
    arrivals = [at for name, _, at in events if name == "token"]
    assert "".join(item["delta"] for item in named(events, "token")) == full, events[:6]
    assert len(arrivals) >= 4 and arrivals[-1] - arrivals[0] >= 1.0, ("the text did not arrive progressively", arrivals)
    done = named(events, "done")[0]
    assert done["assistant"]["run_id"] == named(events, "run")[0]["run_id"] and full in done["assistant"]["content"], done
    return {"token_events": len(arrivals), "spread_s": round(arrivals[-1] - arrivals[0], 2)}


def retention(binary, database):
    """Relayed text leaves the store on a timer: right after a restart, and
    later while nothing at all is happening."""
    left = query(database, "SELECT COUNT(*) FROM run_token_chunks")[0][0]
    assert left > 0, "earlier scenarios left nothing to clean"
    time.sleep(1.2)
    with environment(REDDINGTON_STREAM_RETAIN_SECS=1, REDDINGTON_STREAM_OPEN_RETAIN_SECS=60, REDDINGTON_JANITOR_SECS=1):
        with launch(binary, database, worker_mode="external") as base:
            # No request is made: the first janitor pass after a start does this alone.
            deadline = time.monotonic() + 5
            while query(database, "SELECT COUNT(*) FROM run_token_chunks")[0][0] and time.monotonic() < deadline:
                time.sleep(0.1)
            assert query(database, "SELECT COUNT(*) FROM run_token_chunks")[0][0] == 0, "rows survived a restart"
            with launch(binary, database, command=("worker",), worker_mode="external"):
                run_id = start(base, "p50-steady")
                watch = Watch(base, run_id)
                assert watch.end(timeout=30) == "succeeded"
                text = "".join(data["delta"] for name, data, _ in watch.events if name == "token")
                assert text == answer("steady-model"), "a short keep time cut a live stream"
            assert query(database, "SELECT COUNT(*) FROM run_token_chunks WHERE run_id=?", run_id)[0][0] > 0
            # Now nothing happens: no request, no run, no worker.
            idle_from = time.monotonic()
            while query(database, "SELECT COUNT(*) FROM run_token_chunks")[0][0] and time.monotonic() - idle_from < 6:
                time.sleep(0.1)
            idle = time.monotonic() - idle_from
            assert query(database, "SELECT COUNT(*) FROM run_token_chunks")[0][0] == 0, "rows survived an idle system"
            protection = health(base)
            assert protection["relay"]["rows_purged"] >= left, protection["relay"]
            assert protection["counters"]["janitor_passes"] >= 2, protection["counters"]
            assert protection["limits"]["stream_retain_secs"] == 1 and protection["limits"]["janitor_secs"] == 1
            # The run's stored output is untouched by the purge.
            assert answer("steady-model") in json.dumps(call(base, f"/api/runs/{run_id}")["output"]["ask"])
    return {"rows_cleaned_at_restart": left, "idle_cleanup_s": round(idle, 2)}


def mixed_workers(binary, tmp, mock_base):
    """A server running its own workers and a separate worker process share
    one queue. Every run streams whole and ends promptly, whoever ran it."""
    database = Path(tmp) / "mixed.sqlite"
    with environment(REDDINGTON_WORKERS=2):
        with launch(binary, database) as base:
            provider(base, "p50-steady", "steady-model", mock_base)
            call(base, "/api/workflows", method="POST", status=201, payload=flow("p50-steady", llm("p50-steady")))
            with launch(binary, database, command=("worker",), worker_mode="external"):
                watches = [Watch(base, start(base, "p50-steady")) for _ in range(9)]
                for watch in watches:
                    assert watch.end(timeout=60) == "succeeded"
                    text = "".join(data["delta"] for name, data, _ in watch.events if name in {"token", "snapshot"})
                    assert answer("steady-model") in text or text == answer("steady-model"), (watch.run_id, len(text))
                    assert not [name for name, _, _ in watch.events if name == "gap"]
                relayed = query(database, "SELECT COUNT(DISTINCT run_id) FROM run_token_chunks")[0][0]
                streams = health(base)["streams"]
    assert 0 < relayed < 9, ("the two kinds of worker did not share the work", relayed)
    return {"runs": 9, "run_by_worker_process": relayed, "streams_left_in_memory": streams["runs"]}


def bad_limit_is_refused(binary, tmp):
    """A limit that is not a number in range stops the start: it is never silently ignored."""
    for command in ((), ("worker",)):
        result = subprocess.run(
            [str(binary), *command], capture_output=True, text=True, timeout=30,
            env={**os.environ, "REDDINGTON_ADDR": "127.0.0.1:0", "REDDINGTON_DB": str(Path(tmp) / "refused.sqlite"),
                 "REDDINGTON_WORKER": "external", "REDDINGTON_STREAM_QUEUE_BYTES": "unlimited"})
        assert result.returncode != 0 and "REDDINGTON_STREAM_QUEUE_BYTES" in result.stderr, (command, result.returncode, result.stderr[-300:])


def main():
    mock = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    mock_base = f"http://127.0.0.1:{mock.server_address[1]}"
    binary = test_binary()
    report = {}
    try:
        with TemporaryDirectory() as tmp:
            database = Path(tmp) / "phase50.sqlite"
            with launch(binary, database, worker_mode="external") as base:
                for name in ("steady", "medium", "slow", "burst"):
                    provider(base, f"p50-{name}", f"{name}-model", mock_base)
                    call(base, "/api/workflows", method="POST", status=201, payload=flow(f"p50-{name}", llm(f"p50-{name}")))
                protection = health(base)
                assert set(protection) >= {"limits", "counters", "relay", "streams"}, protection
                assert protection["limits"]["stream_queue_bytes"] == 1024 * 1024, protection["limits"]
                report["killed_worker"] = killed_worker(binary, database, base)
                report["stopping_worker"] = stopping_worker(binary, database, base)
                report["faster_than_the_relay"] = faster_than_the_relay(binary, database, base)
                report["chat_through_a_worker"] = chat_through_a_worker(binary, database, base)
                report["overtaken_worker"] = overtaken_worker(binary, database, base)
                streams = health(base)["streams"]
                assert streams["bytes"] <= protection["limits"]["stream_bytes"], streams
            report["retention"] = retention(binary, database)
            report["mixed_workers"] = mixed_workers(binary, tmp, mock_base)
            bad_limit_is_refused(binary, tmp)
            version = query(database, "PRAGMA user_version")[0][0]
            assert version == 71, version
    finally:
        mock.shutdown()
    print(json.dumps({"studio_phase50_relay_protection": "passed", **report}))


if __name__ == "__main__":
    sys.exit(main())
