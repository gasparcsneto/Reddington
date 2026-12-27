"""The metrics page against a real server: it is in the Prometheus text
format, its numbers follow what the instance does (runs by state, the
dead-letter queue, model use, the queue), it is read with the access of
System Health, and nothing on it is content or a secret."""

import json
import os
import re
import sqlite3
import subprocess
import threading
import time
from http.server import ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary
from studio_phase52_run_ceilings_smoke import Handler, REPLY, call, chain, llm, provider, run_to_end, save
from studio_phase60_stop_and_respond_smoke import chain as chain29, transform

SECRET = "sk-PHASE106-NOT-ON-THE-PAGE"
SAMPLE = re.compile(r'^([a-z_][a-z0-9_]*)(?:\{((?:[a-z_][a-z0-9_]*="(?:[^"\\\n]|\\["\\n])*",?)+)\})? (-?[0-9]+(?:\.[0-9]+)?(?:e[+-]?[0-9]+)?)$')
LABEL = re.compile(r'([a-z_][a-z0-9_]*)="((?:[^"\\\n]|\\["\\n])*)"')


def fetch(base, path="/api/system/metrics", token=None):
    headers = {"Authorization": f"Bearer {token}"} if token else {}
    try:
        response = urlopen(Request(base + path, headers=headers), timeout=20)
    except HTTPError as error:
        response = error
    with response:
        return response.status, response.headers.get("Content-Type", ""), response.read().decode()


def parse(text):
    """Reads the page as a strict reader would: every family is declared once, with help and type,
    before its samples; every sample belongs to the family declared last; no series is there twice."""
    assert text.endswith("\n") and "\r" not in text, "the page does not end with a line break"
    families, series, current, awaiting_type = {}, {}, None, None
    for line in text[:-1].split("\n"):
        if line.startswith("# HELP "):
            assert awaiting_type is None, line
            name, _, help_text = line[len("# HELP "):].partition(" ")
            assert name not in families and help_text.strip(), line
            awaiting_type = name
        elif line.startswith("# TYPE "):
            name, kind = line[len("# TYPE "):].split(" ")
            assert name == awaiting_type and kind in {"gauge", "counter"}, line
            families[name] = kind
            current, awaiting_type = name, None
        else:
            matched = SAMPLE.match(line)
            assert matched, ("not a sample line", line)
            name, labels, value = matched.groups()
            assert name == current, ("a sample outside its family", line)
            if families[name] == "counter":
                assert name.endswith("_total"), name
            key = (name, tuple(sorted(LABEL.findall(labels or ""))))
            assert key not in series, ("a series twice", line)
            series[key] = float(value)
    assert awaiting_type is None
    return families, series


def value(series, name, **labels):
    return series[(name, tuple(sorted(labels.items())))]


def read(base, token=None):
    status, kind, text = fetch(base, token=token)
    assert status == 200 and kind == "text/plain; version=0.0.4; charset=utf-8", (status, kind, text[:200])
    return (*parse(text), text)


def numbers_follow_the_instance(base, mock):
    families, before, _ = read(base)
    assert value(before, "reddington_info", version="0.1.0", workflow_schema=str(call(base, "/api/system/health")["schema_version"])) == 1
    assert ("reddington_runs", (("state", "succeeded"),)) not in before, "a state with no run has a line"
    for status in ("open", "replayed", "dismissed"):
        assert value(before, "reddington_dead_letter_entries", status=status) == 0
    assert value(before, "reddington_queue_workers", state="alive") >= 1
    assert abs(value(before, "reddington_process_start_time_seconds") - time.time()) < 600
    assert value(before, "reddington_process_resident_memory_bytes") > 1_000_000
    assert value(before, "reddington_run_model_calls_total") == 0

    # Two runs that succeed, one that stops with an error, one that calls a model.
    save(base, chain("p106-plain", [transform("label", operation="template", template="PRIVATE {{input.secret}}", output_field="label")]))
    for n in range(2):
        assert run_to_end(base, "p106-plain", {"secret": f"CARRIED-{n}"})["state"] == "succeeded"
    save(base, chain29("p106-stops", [transform("stop", operation="stop_error", template="PRIVATE-FAILURE {{input.secret}}")]))
    assert run_to_end(base, "p106-stops", {"secret": "CARRIED-2"})["state"] == "dead_letter"
    provider(base, "p106-model", mock, api_key_env="P106_MODEL_KEY")
    save(base, chain("p106-asks", [llm("ask", "p106-model", prompt="PRIVATE-PROMPT")]))
    asked = run_to_end(base, "p106-asks")
    assert asked["state"] == "succeeded", asked

    deadline = time.monotonic() + 10
    while True:
        families, after, text = read(base)
        if value(after, "reddington_dead_letter_entries", status="open") == 1:
            break
        assert time.monotonic() < deadline, "the dead-letter entry did not show"
        time.sleep(0.2)
    assert value(after, "reddington_runs", state="succeeded") == 3
    assert value(after, "reddington_runs", state="dead_letter") == 1
    assert value(after, "reddington_queue_open_runs") == 0
    assert value(after, "reddington_run_model_calls_total") == 1
    assert value(after, "reddington_run_model_tokens_total", direction="completion") == len(REPLY) // 4
    assert value(after, "reddington_run_model_tokens_total", direction="prompt") > 0
    assert value(after, "reddington_queue_claims_total") > value(before, "reddington_queue_claims_total")
    assert value(after, "reddington_database_bytes") > 100_000, value(after, "reddington_database_bytes")
    for state in ("ready", "running", "waiting"):
        assert value(after, "reddington_queue_steps", state=state) == 0

    # Counters do not go down between two reads; the start time does not move.
    _, again, _ = read(base)
    for (name, labels), amount in after.items():
        if families[name] == "counter":
            assert again[(name, labels)] >= amount, (name, labels)
    assert value(again, "reddington_process_start_time_seconds") == value(after, "reddington_process_start_time_seconds")

    # The page agrees with System Health, which shows the same things to a person.
    health = call(base, "/api/system/health")
    assert value(again, "reddington_queue_peak_concurrency") == health["queue"]["peak_concurrency"]
    assert value(again, "reddington_guard_events_total", event="janitor_failures") == health["protection"]["counters"]["janitor_failures"]
    assert set(labels[0][1] for (name, labels) in again if name == "reddington_guard_events_total") == set(health["protection"]["counters"])
    assert health["database"]["size_bytes"] > 100_000, health["database"]

    # Nothing a run carried, nothing a user named, no secret and no name of a variable.
    for needle in ("PRIVATE", "CARRIED", "p106", SECRET, "P106_MODEL_KEY", "127.0.0.1", "workflow_id", "workspace"):
        assert needle not in text, needle
    # Only fixed labels, so the page does not grow with use.
    label_names = {label for (_, labels) in again for label, _ in labels}
    assert label_names == {"version", "workflow_schema", "state", "status", "direction", "event", "what"}, label_names
    return {"families": len(families), "series": len(again), "bytes": len(text)}


def a_waiting_run_shows_in_the_queue(base):
    save(base, chain("p106-waits", [{"id": "pause", "kind": "wait", "wait_ms": 30_000}]))
    run = call(base, "/api/runs", method="POST", status=202, payload={"workflow_id": "p106-waits", "input": {}})["run_id"]
    deadline = time.monotonic() + 10
    while True:
        _, series, _ = read(base)
        if value(series, "reddington_queue_steps", state="waiting") == 1:
            break
        assert time.monotonic() < deadline, "the waiting step did not show"
        time.sleep(0.2)
    assert value(series, "reddington_queue_open_runs") == 1
    call(base, f"/api/runs/{run}/cancel", method="POST")
    deadline = time.monotonic() + 10
    while value(read(base)[1], "reddington_queue_open_runs") != 0:
        assert time.monotonic() < deadline, "the cancelled run still counts as open"
        time.sleep(0.2)
    assert value(read(base)[1], "reddington_runs", state="cancelled") == 1


def with_sign_in_the_page_needs_a_session(binary, tmp):
    auth = Path(tmp) / "members.json"
    os.environ["REDDINGTON_AUTH_FILE"] = str(auth)
    try:
        def add(member, role):
            out = subprocess.run([str(binary), "auth-entry", member, role, "--write"], capture_output=True, text=True, timeout=20)
            assert out.returncode == 0, out.stderr
            return json.loads(out.stdout)["token"]
        tokens = {"olga": add("olga", "owner"), "vera": add("vera", "viewer")}
        with launch(binary, Path(tmp) / "signed.sqlite") as base:
            status, _, text = fetch(base)
            assert status == 401 and "reddington_" not in text, (status, text[:200])
            status, _, text = fetch(base, token="not-a-session")
            assert status == 401 and "reddington_" not in text, (status, text[:200])
            # A member's own token is not a session.
            status, _, text = fetch(base, token=tokens["vera"])
            assert status == 401 and "reddington_" not in text, (status, text[:200])
            for member in ("vera", "olga"):
                session = call(base, "/api/session", method="POST", payload={"id": member, "token": tokens[member]})["token"]
                families, series, text = read(base, token=session)
                assert value(series, "reddington_queue_workers", state="alive") >= 1
                assert tokens[member] not in text and session not in text and member not in text
            # The access is that of System Health.
            assert fetch(base, "/api/system/health")[0] == 401
    finally:
        os.environ.pop("REDDINGTON_AUTH_FILE", None)


def main():
    binary = test_binary()
    report = {}
    mock = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    os.environ["P106_MODEL_KEY"] = SECRET
    saved_auth = os.environ.pop("REDDINGTON_AUTH_FILE", None)
    try:
        with TemporaryDirectory() as tmp:
            database = Path(tmp) / "phase106.sqlite"
            with launch(binary, database) as base:
                report.update(numbers_follow_the_instance(base, f"http://127.0.0.1:{mock.server_address[1]}"))
                a_waiting_run_shows_in_the_queue(base)
                # Other methods are not served, and the page is not under a second address.
                for method in ("POST", "DELETE"):
                    try:
                        urlopen(Request(base + "/api/system/metrics", b"", method=method), timeout=20)
                        raise AssertionError(method)
                    except HTTPError as error:
                        assert error.code == 405, (method, error.code)
                started = time.perf_counter()
                for _ in range(20):
                    read(base)
                report["read_ms"] = round((time.perf_counter() - started) * 1000 / 20, 1)
            # With the workers in a process of their own, the page still answers, and for the whole database.
            with launch(binary, database, worker_mode="external") as base:
                # No worker yet: the page says so, as System Health does.
                _, series, _ = read(base)
                assert value(series, "reddington_runs", state="succeeded") == 3
                assert value(series, "reddington_queue_workers", state="alive") == 0
                with launch(binary, database, command=("worker",)):
                    deadline = time.monotonic() + 10
                    while value(read(base)[1], "reddington_queue_workers", state="alive") < 1:
                        assert time.monotonic() < deadline, "the worker process did not show as alive"
                        time.sleep(0.2)
                    assert run_to_end(base, "p106-plain", {"secret": "CARRIED-3"})["state"] == "succeeded"
                    assert value(read(base)[1], "reddington_runs", state="succeeded") == 4
            assert sqlite3.connect(database).execute("pragma user_version").fetchone()[0] == 72
            with_sign_in_the_page_needs_a_session(binary, tmp)
    finally:
        mock.shutdown()
        os.environ.pop("P106_MODEL_KEY", None)
        if saved_auth is not None:
            os.environ["REDDINGTON_AUTH_FILE"] = saved_auth
    print("phase 106 metrics smoke: ok", json.dumps(report))


if __name__ == "__main__":
    main()
