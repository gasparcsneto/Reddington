"""Exercise agent/crew step traces and the workspace audit log."""

import json
import sqlite3
import time
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, max_schema, test_binary
from stand_in_model import serving

WORKSPACE = "phase34-lab"
SECRET = "sk-phase34-secret-token"
VAR_VALUE = "hello-studio"


def scoped(path, workspace_id=WORKSPACE):
    join = "&" if "?" in path else "?"
    return f"{path}{join}workspace_id={workspace_id}"


def call(base, path, *, method="GET", payload=None, status=200, timeout=30):
    body = None if payload is None else json.dumps(payload).encode()
    headers = {"Content-Type": "application/json"} if body is not None else {}
    try:
        response = urlopen(Request(base + path, body, headers, method=method), timeout=timeout)
    except HTTPError as error:
        response = error
    with response:
        raw = response.read()
        if isinstance(status, (list, tuple, set)):
            assert response.status in status, (path, response.status, status, raw)
        else:
            assert response.status == status, (path, response.status, status, raw)
        content_type = response.headers.get_content_type()
        if not raw or content_type != "application/json":
            return raw
        return json.loads(raw)


def publish(base, workflow, status=201):
    return call(
        base,
        scoped("/api/workflows"),
        method="POST",
        payload={"workflow": workflow, "expected_revision": None},
        status=status,
    )


def wait_run(base, run_id, timeout=16):
    deadline = time.time() + timeout
    run = None
    while time.time() < deadline:
        run = call(base, f"/api/runs/{run_id}")
        if run["state"] in {"succeeded", "failed", "dead_letter", "cancelled"}:
            return run
        time.sleep(0.05)
    raise AssertionError(run)


def assert_no_secrets(payload):
    encoded = payload if isinstance(payload, (str, bytes)) else json.dumps(payload)
    if isinstance(encoded, bytes):
        encoded = encoded.decode()
    assert SECRET not in encoded, encoded
    assert VAR_VALUE not in encoded, encoded
    assert "sk-" not in encoded, encoded
    assert "Bearer " not in encoded, encoded


def agent_workflow():
    return {
        "schema_version": 16,
        "id": "phase34-agent-crew",
        "name": "Phase 34 agent crew",
        "permission_mode": "full_access",
        "nodes": [
            {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
            {
                "id": "writer",
                "kind": "agent",
                "agent_id": "local-writer",
                "agent": {
                    "profile_id": "local-writer",
                    "prompt": "Write from the input.",
                    "output_field": "reply",
                },
            },
            {
                "id": "crew",
                "kind": "crew",
                "crew": {
                    "mode": "sequential",
                    "rounds": 1,
                    "task_prompt": "Review: {{input.prompt}}",
                    "members": [
                        {
                            "id": "researcher",
                            "name": "Researcher",
                            "role": "Researcher",
                            "provider_id": "phase34-model",
                            "system_prompt": "Write a short brief.",
                        },
                        {
                            "id": "critic",
                            "name": "Critic",
                            "role": "Critic",
                            "provider_id": "phase34-model",
                            "system_prompt": "Critique the brief.",
                        },
                    ],
                },
            },
        ],
        "edges": [
            {"from": "start", "from_port": "main", "to": "writer", "to_port": "main"},
            {"from": "writer", "from_port": "main", "to": "crew", "to_port": "main"},
        ],
    }


def failing_workflow():
    return {
        "schema_version": 14,
        "id": "phase34-fail",
        "name": "Phase 34 fail",
        "permission_mode": "full_access",
        "nodes": [
            {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
            {
                "id": "fetch",
                "kind": "http",
                "http": {
                    "method": "GET",
                    "url": "http://127.0.0.1:1/phase34-fail",
                    "timeout_ms": 1500,
                    "allow_private_hosts": True,
                },
            },
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "fetch", "to_port": "main"}],
    }


def main():
    binary = test_binary()
    with TemporaryDirectory() as directory:
        db = Path(directory) / "phase34.sqlite"
        # A crew in which no member gets an answer fails, so its members get a model that answers.
        with serving() as model, launch(binary, db) as base:
            call(
                base,
                "/api/workspaces",
                method="POST",
                status=201,
                payload={"id": WORKSPACE, "name": "Phase 34 lab"},
            )
            call(base, "/api/model-providers", method="POST", status=201, payload={
                "id": "phase34-model", "name": "Phase 34 model", "kind": "openai_compatible",
                "classification": "standard", "locality": "local", "model_id": "stand-in",
                "base_url": model, "enabled": True,
            })
            publish(base, agent_workflow())
            queued = call(
                base,
                "/api/runs",
                method="POST",
                status=202,
                payload={
                    "workflow_id": "phase34-agent-crew",
                    "input": {"prompt": "trace me", "note": SECRET},
                },
            )
            finished = wait_run(base, queued["run_id"])
            assert finished["state"] == "succeeded", finished
            steps = call(base, f"/api/runs/{queued['run_id']}/agent-steps")
            assert steps["run_id"] == queued["run_id"], steps
            assert steps["total_steps"] >= 4, steps
            assert steps["total_duration_ms"] >= 0, steps
            kinds = {step["node_kind"] for step in steps["steps"]}
            assert {"agent", "crew"} <= kinds, steps
            types = {step["step_type"] for step in steps["steps"]}
            assert "thought" in types, steps
            assert "final_answer" in types or "handoff" in types, steps
            writer = call(base, f"/api/runs/{queued['run_id']}/agent-steps?node_id=writer")
            assert writer["steps"], writer
            assert all(step["node_id"] == "writer" for step in writer["steps"]), writer
            assert any(step["step_type"] == "thought" for step in writer["steps"]), writer
            assert any(step["step_type"] == "final_answer" for step in writer["steps"]), writer
            crew = call(base, f"/api/runs/{queued['run_id']}/agent-steps?node_id=crew")
            assert crew["steps"], crew
            assert all(step["node_id"] == "crew" for step in crew["steps"]), crew
            assert any(step["step_type"] == "handoff" for step in crew["steps"]), crew
            writer_step = next(step for step in finished["steps"] if step["node_id"] == "writer")
            assert writer_step["output"]["agent_steps"], writer_step
            crew_step = next(step for step in finished["steps"] if step["node_id"] == "crew")
            assert crew_step["output"]["agent_steps"], crew_step
            assert_no_secrets(steps)
            assert_no_secrets(writer)
            assert_no_secrets(crew)

            credential = call(
                base,
                "/api/credentials",
                method="POST",
                status=201,
                payload={
                    "id": "phase34-bearer",
                    "workspace_id": WORKSPACE,
                    "name": "Phase 34 bearer",
                    "kind": "bearer_token",
                    "env_var_name": "PHASE34_HTTP_TOKEN",
                    "notes": "env names only",
                },
            )
            assert credential["id"] == "phase34-bearer", credential
            call(base, "/api/credentials/phase34-bearer", method="DELETE", status=204)

            variable = call(
                base,
                "/api/variables",
                method="POST",
                status=201,
                payload={
                    "id": "phase34-var",
                    "workspace_id": WORKSPACE,
                    "key": "PHASE34_NOTE",
                    "value": VAR_VALUE,
                    "description": "plain studio variable",
                },
            )
            assert variable["key"] == "PHASE34_NOTE", variable
            call(
                base,
                scoped("/api/variables/phase34-var"),
                method="PUT",
                payload={
                    "workspace_id": WORKSPACE,
                    "key": "PHASE34_NOTE",
                    "value": VAR_VALUE + "-updated",
                    "description": "updated",
                },
            )

            publish(base, failing_workflow())
            failed = call(
                base,
                "/api/runs",
                method="POST",
                status=202,
                payload={"workflow_id": "phase34-fail", "input": {"prompt": "fail me"}},
            )
            dead = wait_run(base, failed["run_id"])
            assert dead["state"] in {"failed", "dead_letter"}, dead
            listing = call(base, scoped("/api/dlq?status=open"))
            assert listing["entries"], listing
            entry = listing["entries"][0]
            call(
                base,
                f"/api/dlq/{entry['id']}/replay",
                method="POST",
                payload={},
                timeout=20,
            )

            audit = call(base, scoped("/api/audit?limit=100"))
            assert audit["count"] >= 4, audit
            actions = {(event["entity_type"], event["action"]) for event in audit["events"]}
            assert ("workflow", "create") in actions, audit
            assert ("credential", "create") in actions, audit
            assert ("credential", "delete") in actions, audit
            assert ("variable", "create") in actions, audit
            assert ("variable", "update") in actions, audit
            assert ("dlq", "replay") in actions, audit
            filtered = call(base, scoped("/api/audit?entity_type=credential&action=create"))
            assert filtered["events"], filtered
            assert all(event["entity_type"] == "credential" for event in filtered["events"]), filtered
            searched = call(base, scoped("/api/audit?q=PHASE34_NOTE"))
            assert searched["events"], searched
            exported = call(base, scoped("/api/audit?format=json"))
            assert exported["events"], exported
            csv_body = call(base, scoped("/api/audit?format=csv"))
            csv_text = csv_body.decode() if isinstance(csv_body, bytes) else csv_body
            assert "entity_type" in csv_text, csv_text
            assert "credential" in csv_text, csv_text
            assert_no_secrets(audit)
            assert_no_secrets(filtered)
            assert_no_secrets(exported)
            assert_no_secrets(csv_text)

            stored = sqlite3.connect(db).execute(
                "SELECT input_summary_json, output_summary_json FROM run_agent_steps"
            ).fetchall()
            assert stored, stored
            for row in stored:
                assert_no_secrets(row[0])
                assert_no_secrets(row[1])
            audit_rows = sqlite3.connect(db).execute(
                "SELECT summary, metadata_json FROM audit_events"
            ).fetchall()
            assert audit_rows, audit_rows
            for row in audit_rows:
                assert_no_secrets(row[0])
                assert_no_secrets(row[1])
                assert VAR_VALUE not in (row[0] or "")
                assert VAR_VALUE not in (row[1] or "")

            health = call(base, "/api/system/health")
            assert health["schema_version"] == max_schema(), health
            assert health["studio_phase"] == 35, health
            version = sqlite3.connect(db).execute("PRAGMA user_version").fetchone()[0]
            assert version == 65, version
            tables = {
                row[0]
                for row in sqlite3.connect(db).execute(
                    "SELECT name FROM sqlite_master WHERE type='table'"
                )
            }
            assert {"run_agent_steps", "audit_events"} <= tables, tables

    print(json.dumps({"studio_phase34_api": "passed"}))


if __name__ == "__main__":
    main()
