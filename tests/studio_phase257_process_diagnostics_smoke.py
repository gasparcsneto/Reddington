"""Sample real process usage and verify the Owner-only diagnostic download."""

import json
import os
from pathlib import Path
import re
import sys
from tempfile import TemporaryDirectory
import time
from unittest.mock import patch
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, max_schema, test_binary
from studio_phase41_access_roles_smoke import call, new_member


HEALTH = "/api/system/health"
DIAGNOSTICS = "/api/system/diagnostics"
PRIVATE = "c13-private-workspace-contents"
ENV_NAME = "OPENAI_API_KEY"
ENV_VALUE = "synthetic diagnostic fixture environment value"
QUEUE_FIELDS = {"workers_configured", "workers_alive", "workers_busy", "ready_steps",
                "leased_steps", "sleeping_steps", "open_runs", "lease_recoveries"}
DATABASE_FIELDS = {"ok", "size_bytes", "workspaces_count", "workflows_count", "runs_count"}


def fetch_download(base, token=None, status=200):
    headers = {"Authorization": f"Bearer {token}"} if token else {}
    try:
        response = urlopen(Request(base + DIAGNOSTICS, headers=headers), timeout=30)
    except HTTPError as error:
        response = error
    with response:
        assert response.status == status, (response.status, status)
        if status != 200:
            assert response.headers.get("Content-Disposition") is None
            return None, None
        assert response.headers.get_content_type() == "application/json"
        assert re.fullmatch(r'attachment;\s*filename="?reddington-diagnostics\.json"?',
                            response.headers.get("Content-Disposition", ""))
        assert "no-store" in response.headers.get("Cache-Control", "").lower()
        raw = response.read().decode()
        return json.loads(raw), raw


def counters(usage):
    assert set(usage) == {"supported", "sampled_monotonic_micros", "cpu_total_micros",
                          "resident_memory_bytes"}, usage
    assert type(usage["supported"]) is bool
    if sys.platform.startswith("linux"):
        assert usage["supported"], "the Linux server should have real process counters"
    if usage["supported"]:
        assert type(usage["sampled_monotonic_micros"]) is int and usage["sampled_monotonic_micros"] >= 0
        assert type(usage["cpu_total_micros"]) is int and usage["cpu_total_micros"] >= 0
        assert type(usage["resident_memory_bytes"]) is int and usage["resident_memory_bytes"] > 0
    return usage


def process_cpu_ticks(pid):
    # Fields 14 and 15 in procfs, after the potentially spaced command name.
    fields = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
    return int(fields[11]) + int(fields[12])


def workflow():
    nodes = [{"id": "begin", "kind": "trigger", "trigger": {"trigger_type": "manual"}}]
    nodes.extend({"id": f"work-{number}", "kind": "set",
                  "fields": {"position": number, "fixture": PRIVATE}} for number in range(24))
    return {"id": "private-c13-flow", "name": PRIVATE, "schema_version": max_schema(),
            "permission_mode": "auto", "nodes": nodes,
            "edges": [{"from": left["id"], "to": right["id"], "from_port": "main", "to_port": "main"}
                      for left, right in zip(nodes, nodes[1:])]}


def exercise(base, owner, viewer, flow):
    run_id = call(base, "/api/runs", token=owner, method="POST", status=202,
                  payload={"workflow_id": flow["id"], "input": {"fixture": PRIVATE}})["run_id"]
    deadline = time.monotonic() + 25
    while time.monotonic() < deadline:
        result = call(base, f"/api/runs/{run_id}", token=viewer)
        if result["state"] in {"succeeded", "dead_letter", "cancelled"}:
            assert result["state"] == "succeeded", result["state"]
            final, = [step for step in result["steps"] if step["node_id"] == "work-23"]
            assert final["output"]["position"] == 23
            return
        time.sleep(0.05)
    raise AssertionError("local diagnostic fixture did not finish")


def check(base, pid, database, auth, sessions, fixture_secrets):
    owner, viewer, editor = (sessions[name] for name in ("owner", "viewer", "editor"))
    fetch_download(base, status=401)
    fetch_download(base, viewer, status=403)
    fetch_download(base, editor, status=403)
    metrics = call(base, "/api/system/metrics", token=viewer, raw=True)
    assert "reddington_queue_workers" in metrics
    health = call(base, HEALTH, token=viewer)
    assert {entry["name"]: entry["configured"] for entry in health["env"]}[ENV_NAME]
    initial = counters(health["process_usage"])

    flow = workflow()
    call(base, "/api/workflows", token=owner, method="POST", status=201,
         payload={"workflow": flow, "expected_revision": None})
    checks_procfs = sys.platform.startswith("linux")
    for _ in range(3):
        exercise(base, owner, viewer, flow)
        before = process_cpu_ticks(pid) if checks_procfs else None
        latest = counters(call(base, HEALTH, token=viewer)["process_usage"])
        after = process_cpu_ticks(pid) if checks_procfs else None
        if latest["supported"]:
            assert latest["sampled_monotonic_micros"] > initial["sampled_monotonic_micros"]
            assert latest["cpu_total_micros"] >= initial["cpu_total_micros"]
        if checks_procfs:
            rate = os.sysconf("SC_CLK_TCK")
            measured = latest["cpu_total_micros"] * rate
            # Two process counters can each round to their own tick in procfs.
            assert (before - 2) * 1_000_000 <= measured <= (after + 2) * 1_000_000
        if not latest["supported"] or latest["cpu_total_micros"] > initial["cpu_total_micros"]:
            break
    else:
        raise AssertionError("CPU usage did not advance across three local workflow runs")

    report, raw = fetch_download(base, owner)
    assert set(report) == {"version", "sampled_at_ms", "workflow_schema", "process_usage", "database", "queue",
                           "scheduler_active", "watchdog_failed_checks"}
    assert report["version"] == 1 and report["workflow_schema"] == health["schema_version"]
    assert type(report["sampled_at_ms"]) is int and report["sampled_at_ms"] > 0
    assert type(report["scheduler_active"]) is bool
    assert type(report["watchdog_failed_checks"]) is int and report["watchdog_failed_checks"] >= 0
    assert set(report["database"]) == DATABASE_FIELDS
    assert report["database"]["ok"] is True and report["database"]["size_bytes"] > 0
    assert report["database"]["runs_count"] > 0
    assert set(report["queue"]) == QUEUE_FIELDS
    assert all(type(value) is int and value >= 0 for value in report["queue"].values())
    usage = counters(report["process_usage"])
    if usage["supported"]:
        assert usage["cpu_total_micros"] >= latest["cpu_total_micros"]
        assert usage["sampled_monotonic_micros"] > latest["sampled_monotonic_micros"]
    hidden = (PRIVATE, flow["id"], database.name, str(database), str(auth), ENV_NAME, ENV_VALUE,
              *sessions.values(), *fixture_secrets)
    assert not any(value in raw for value in hidden), "diagnostics included a private fixture value"


def main():
    binary = test_binary()
    with TemporaryDirectory() as folder:
        root = Path(folder)
        database = root / "c13-private-database.sqlite"
        auth = root / "c13-private-members.json"
        auth.touch(mode=0o600)
        entries, initial_secrets = [], {}
        for role in ("owner", "viewer", "editor"):
            entry, initial_secrets[role] = new_member(binary, f"c13-{role}", role)
            entries.append(entry)
        auth.write_text(json.dumps(entries))
        settings = {"REDDINGTON_AUTH_FILE": str(auth), ENV_NAME: ENV_VALUE}
        with patch.dict(os.environ, settings), launch(binary, database, include_pid=True) as (base, pid):
            sessions = {role: call(base, "/api/session", method="POST",
                                   payload={"id": f"c13-{role}", "token": secret})["token"]
                        for role, secret in initial_secrets.items()}
            check(base, pid, database, auth, sessions, initial_secrets.values())
    print(json.dumps({"studio_phase257_process_diagnostics": "passed"}))


if __name__ == "__main__":
    main()
