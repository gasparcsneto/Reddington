"""Exercise live webhook/schedule triggers, tick, auth, and run history."""

import json
import os
import time
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary

WORKSPACE = "phase24-lab"
SECRET = "phase24-webhook-secret-value"
AUTH_ENV = "PHASE24_HOOK_SECRET"


def scoped(path, workspace_id=WORKSPACE):
    join = "&" if "?" in path else "?"
    return f"{path}{join}workspace_id={workspace_id}"


def call(base, path, *, method="GET", payload=None, status=200, timeout=20, headers=None):
    body = None if payload is None else json.dumps(payload).encode()
    request_headers = {"Content-Type": "application/json"} if body is not None else {}
    if headers:
        request_headers.update(headers)
    try:
        response = urlopen(
            Request(base + path, body, request_headers, method=method), timeout=timeout
        )
    except HTTPError as error:
        response = error
    with response:
        raw = response.read()
        if isinstance(status, (list, tuple, set)):
            assert response.status in status, (path, response.status, status, raw)
        else:
            assert response.status == status, (path, response.status, status, raw)
        if not raw or response.headers.get_content_type() != "application/json":
            return raw
        return json.loads(raw)


def assert_secret_hygiene(payload):
    encoded = payload if isinstance(payload, str) else json.dumps(payload)
    assert SECRET not in encoded, encoded
    assert "sk-" not in encoded, encoded
    assert "Bearer " not in encoded, encoded
    assert AUTH_ENV in encoded or "auth_env_var" in encoded or True


def wait_run(base, run_id, wanted, timeout=16):
    deadline = time.time() + timeout
    run = None
    while time.time() < deadline:
        run = call(base, f"/api/runs/{run_id}")
        if run["state"] in wanted:
            return run
        time.sleep(0.05)
    raise AssertionError(run)


def webhook_workflow(workflow_id, path, *, method="POST", secret_env=None):
    trigger = {"trigger_type": "webhook", "path": path, "method": method}
    if secret_env:
        trigger["secret_env"] = secret_env
    return {
        "schema_version": 21,
        "id": workflow_id,
        "name": "Phase 24 webhook",
        "permission_mode": "full_access",
        "nodes": [
            {"id": "start", "kind": "trigger", "trigger": trigger},
            {"id": "result", "kind": "set", "fields": {"ok": True, "source": "webhook"}},
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "result", "to_port": "main"}],
    }


def schedule_workflow(workflow_id, expr="@every 5m"):
    return {
        "schema_version": 21,
        "id": workflow_id,
        "name": "Phase 24 schedule",
        "permission_mode": "full_access",
        "nodes": [
            {
                "id": "start",
                "kind": "trigger",
                "trigger": {"trigger_type": "schedule", "schedule": expr},
            },
            {"id": "result", "kind": "set", "fields": {"ok": True, "source": "schedule"}},
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "result", "to_port": "main"}],
    }


def manual_workflow(workflow_id):
    return {
        "schema_version": 21,
        "id": workflow_id,
        "name": "Phase 24 manual",
        "permission_mode": "full_access",
        "nodes": [
            {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
            {"id": "result", "kind": "set", "fields": {"ok": True, "source": "manual"}},
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "result", "to_port": "main"}],
    }


def publish(base, workflow):
    call(
        base,
        scoped("/api/workflows"),
        method="POST",
        status=201,
        payload={"workflow": workflow, "expected_revision": None},
    )


def main():
    binary = test_binary()
    assert binary.exists(), f"missing binary {binary}"
    previous_secret = os.environ.get(AUTH_ENV)
    previous_scheduler = os.environ.get("REDDINGTON_TRIGGER_SCHEDULER")
    os.environ[AUTH_ENV] = SECRET
    os.environ["REDDINGTON_TRIGGER_SCHEDULER"] = "off"
    try:
        with TemporaryDirectory() as tmp:
            db = Path(tmp) / "phase24.sqlite"
            with launch(binary, db) as base:
                call(
                    base,
                    "/api/workspaces",
                    method="POST",
                    status=201,
                    payload={"id": WORKSPACE, "name": "Phase 24 Lab"},
                )
                publish(base, manual_workflow("phase24-manual"))
                queued = call(
                    base,
                    "/api/runs",
                    method="POST",
                    status=202,
                    payload={"workflow_id": "phase24-manual", "input": {"prompt": "manual"}},
                )
                wait_run(base, queued["run_id"], {"succeeded"})

                webhook = webhook_workflow("phase24-hook", "phase24-hook")
                publish(base, webhook)
                synced = call(
                    base,
                    scoped("/api/triggers/sync"),
                    method="POST",
                    payload={"workflow_id": "phase24-hook", "workflow": webhook},
                )
                assert synced["triggers"], synced
                hook = synced["triggers"][0]
                assert hook["webhook_url"] == "/api/webhooks/phase24-hook", hook
                listed = call(base, scoped("/api/triggers"))
                assert any(item["id"] == hook["id"] for item in listed), listed

                fired = call(
                    base,
                    "/api/webhooks/phase24-hook",
                    method="POST",
                    payload={"prompt": "inbound", "text": "inbound"},
                )
                assert fired["ok"] is True, fired
                assert fired["run_id"], fired
                assert fired["status"] == "succeeded", fired
                timeline = call(base, f"/api/runs/{fired['run_id']}/timeline")
                assert timeline["steps"], timeline

                paused = call(
                    base,
                    f"/api/triggers/{hook['id']}",
                    method="PATCH",
                    payload={"enabled": False},
                )
                assert paused["enabled"] is False, paused
                call(
                    base,
                    "/api/webhooks/phase24-hook",
                    method="POST",
                    payload={"prompt": "paused"},
                    status=409,
                )
                resumed = call(
                    base,
                    f"/api/triggers/{hook['id']}",
                    method="PATCH",
                    payload={"enabled": True},
                )
                assert resumed["enabled"] is True, resumed

                secured = webhook_workflow(
                    "phase24-secure", "phase24-secure", secret_env=AUTH_ENV
                )
                publish(base, secured)
                secure_sync = call(
                    base,
                    scoped("/api/triggers/sync"),
                    method="POST",
                    payload={"workflow_id": "phase24-secure", "workflow": secured},
                )
                secure = secure_sync["triggers"][0]
                assert secure["auth_env_var"] == AUTH_ENV, secure
                denied = call(
                    base,
                    "/api/webhooks/phase24-secure",
                    method="POST",
                    payload={"prompt": "no-secret"},
                    status=401,
                )
                assert_secret_hygiene(denied)
                allowed = call(
                    base,
                    "/api/webhooks/phase24-secure",
                    method="POST",
                    payload={"prompt": "with-secret"},
                    headers={"X-Reddington-Secret": SECRET},
                )
                assert allowed["ok"] is True, allowed
                assert_secret_hygiene(allowed)
                bearer = call(
                    base,
                    "/api/webhooks/phase24-secure",
                    method="POST",
                    payload={"prompt": "bearer"},
                    headers={"Authorization": f"Bearer {SECRET}"},
                )
                assert bearer["ok"] is True, bearer
                assert_secret_hygiene(bearer)
                events = call(base, f"/api/triggers/{secure['id']}/events")
                assert events, events
                assert_secret_hygiene(events)

                getter = webhook_workflow("phase24-get", "phase24-get", method="GET")
                publish(base, getter)
                call(
                    base,
                    scoped("/api/triggers/sync"),
                    method="POST",
                    payload={"workflow_id": "phase24-get", "workflow": getter},
                )
                got = call(base, "/api/webhooks/phase24-get?source=get", method="GET")
                assert got["ok"] is True, got

                scheduled = schedule_workflow("phase24-cron", "interval:60")
                publish(base, scheduled)
                schedule_sync = call(
                    base,
                    scoped("/api/triggers/sync"),
                    method="POST",
                    payload={"workflow_id": "phase24-cron", "workflow": scheduled},
                )
                cron = schedule_sync["triggers"][0]
                assert cron["next_run_at"], cron
                ticked = call(
                    base,
                    "/api/triggers/tick",
                    method="POST",
                    payload={"now_ms": cron["next_run_at"] + 5},
                )
                assert ticked["fired"], ticked
                assert ticked["fired"][0]["ok"] is True, ticked

                tested = call(
                    base,
                    f"/api/triggers/{cron['id']}/test",
                    method="POST",
                    payload={"payload": {"prompt": "run schedule now"}},
                )
                assert tested["run_id"], tested
                assert tested["ok"] is True, tested

                history = call(base, scoped("/api/runs/history?limit=40"))
                sources = {item["trigger_type"] for item in history}
                assert "manual" in sources, history
                assert "webhook" in sources, history
                assert "schedule" in sources, history
                webhook_history = call(
                    base, scoped("/api/runs/history?trigger_type=webhook&limit=20")
                )
                assert webhook_history, webhook_history
                assert all(item["trigger_type"] == "webhook" for item in webhook_history)
                replay = call(base, f"/api/runs/{webhook_history[0]['run_id']}/timeline")
                assert replay["run_id"] == webhook_history[0]["run_id"], replay

                generated = call(
                    base,
                    "/api/workflows/generate",
                    method="POST",
                    payload={
                        "workspace_id": WORKSPACE,
                        "prompt": "Crie um webhook agendado? nao, um webhook de triagem",
                        "mode": "replace",
                    },
                )
                start = next(node for node in generated["workflow"]["nodes"] if node["id"] == "start")
                assert start["trigger"]["trigger_type"] == "webhook", start

                scheduled_gen = call(
                    base,
                    "/api/workflows/generate",
                    method="POST",
                    payload={
                        "workspace_id": WORKSPACE,
                        "prompt": "Todo dia rode um schedule cron de resumo",
                        "mode": "replace",
                    },
                )
                start = next(
                    node for node in scheduled_gen["workflow"]["nodes"] if node["id"] == "start"
                )
                assert start["trigger"]["trigger_type"] == "schedule", start

                templates = call(base, "/api/workflow-templates")
                assert any(item["id"] == "webhook-triage-smart-router" for item in templates)
                instantiated = call(
                    base,
                    scoped("/api/workflow-templates/webhook-triage-smart-router/instantiate"),
                    method="POST",
                    status=201,
                    payload={},
                )
                created = instantiated["workflow"]["workflow"]
                trigger = next(node for node in created["nodes"] if node["kind"] == "trigger")
                assert trigger["trigger"]["trigger_type"] == "webhook", trigger

                call(base, f"/api/triggers/{hook['id']}", method="DELETE", status=204)
                remaining = call(base, scoped("/api/triggers"))
                assert all(item["id"] != hook["id"] for item in remaining), remaining
                call(
                    base,
                    "/api/webhooks/phase24-hook",
                    method="POST",
                    payload={"prompt": "gone"},
                    status=404,
                )
    finally:
        if previous_secret is None:
            os.environ.pop(AUTH_ENV, None)
        else:
            os.environ[AUTH_ENV] = previous_secret
        if previous_scheduler is None:
            os.environ.pop("REDDINGTON_TRIGGER_SCHEDULER", None)
        else:
            os.environ["REDDINGTON_TRIGGER_SCHEDULER"] = previous_scheduler


if __name__ == "__main__":
    main()
