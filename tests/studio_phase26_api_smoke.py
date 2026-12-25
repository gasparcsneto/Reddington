"""Exercise schema-23 notify nodes, notifications feed, and run comparison."""

import json
import os
import sqlite3
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary

WORKSPACE = "phase26-lab"
WEBHOOK_ENV = "PHASE26_WEBHOOK_URL"
MISSING_ENV = "PHASE26_MISSING_WEBHOOK"
SECRET_URL = "http://127.0.0.1:{port}/hooks/phase26-secret-token"


class HookHandler(BaseHTTPRequestHandler):
    received = []

    def do_POST(self):
        length = int(self.headers.get("Content-Length", "0"))
        body = self.rfile.read(length)
        HookHandler.received.append(body)
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(b'{"ok":true}')

    def log_message(self, format, *args):
        return


def scoped(path, workspace_id=WORKSPACE):
    join = "&" if "?" in path else "?"
    return f"{path}{join}workspace_id={workspace_id}"


def call(base, path, *, method="GET", payload=None, status=200, timeout=20):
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
        if not raw or response.headers.get_content_type() != "application/json":
            return raw
        return json.loads(raw)


def wait_run(base, run_id, wanted, timeout=16):
    deadline = time.time() + timeout
    run = None
    while time.time() < deadline:
        run = call(base, f"/api/runs/{run_id}")
        if run["state"] in wanted:
            return run
        time.sleep(0.05)
    raise AssertionError(run)


def publish(base, workflow):
    return call(
        base,
        scoped("/api/workflows"),
        method="POST",
        payload={"workflow": workflow, "expected_revision": None},
        status=201,
    )


def run_workflow(base, workflow_id, payload):
    queued = call(
        base,
        "/api/runs",
        method="POST",
        status=202,
        payload={"workflow_id": workflow_id, "input": payload},
    )
    return queued["run_id"], wait_run(base, queued["run_id"], {"succeeded", "failed", "dead_letter"})


def notify_workflow(workflow_id, notify, schema=23):
    return {
        "schema_version": schema,
        "id": workflow_id,
        "name": "Phase 26 notify",
        "permission_mode": "full_access",
        "nodes": [
            {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
            {"id": "alert", "kind": "notify", "notify": notify},
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "alert", "to_port": "main"}],
    }


def set_workflow(workflow_id, value):
    return {
        "schema_version": 22,
        "id": workflow_id,
        "name": "Phase 26 compare",
        "permission_mode": "full_access",
        "nodes": [
            {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
            {"id": "result", "kind": "set", "fields": {"label": value}},
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "result", "to_port": "main"}],
    }


def assert_secret_hygiene(payload, secret):
    encoded = payload if isinstance(payload, str) else json.dumps(payload)
    assert secret not in encoded, encoded
    assert "phase26-secret-token" not in encoded, encoded
    assert "hooks.slack.com" not in encoded, encoded


def main():
    binary = test_binary()
    hook = ThreadingHTTPServer(("127.0.0.1", 0), HookHandler)
    thread = threading.Thread(target=hook.serve_forever, daemon=True)
    thread.start()
    port = hook.server_address[1]
    secret_url = SECRET_URL.format(port=port)
    os.environ[WEBHOOK_ENV] = secret_url
    os.environ.pop(MISSING_ENV, None)

    with TemporaryDirectory() as tmp:
        db = Path(tmp) / "phase26.sqlite"
        with launch(binary, db) as base:
            call(
                base,
                "/api/workspaces",
                method="POST",
                status=201,
                payload={"id": WORKSPACE, "name": "Phase 26 Lab"},
            )

            publish(
                base,
                notify_workflow(
                    "phase26-in-app",
                    {
                        "channel": "in_app",
                        "title": "In-app alert",
                        "message": "Hello {{prompt}}",
                        "severity": "success",
                        "dry_run": True,
                    },
                ),
            )
            _, in_app = run_workflow(base, "phase26-in-app", {"prompt": "studio"})
            assert in_app["state"] == "succeeded", in_app
            in_app_step = next(step for step in in_app["steps"] if step["node_id"] == "alert")
            assert in_app_step["output"]["status"] == "delivered", in_app_step
            assert in_app_step["output"]["channel"] == "in_app", in_app_step

            for channel in ("slack", "discord", "telegram"):
                notify = {
                    "channel": channel,
                    "title": f"{channel} alert",
                    "message": "Preview {{prompt}}",
                    "severity": "warning",
                    "dry_run": True,
                }
                if channel == "telegram":
                    notify["bot_token_env"] = "PHASE26_TELEGRAM_TOKEN"
                    notify["chat_id"] = "4242"
                else:
                    notify["webhook_url_env"] = WEBHOOK_ENV
                workflow_id = f"phase26-{channel}-dry"
                publish(base, notify_workflow(workflow_id, notify))
                _, run = run_workflow(base, workflow_id, {"prompt": channel})
                assert run["state"] == "succeeded", run
                step = next(item for item in run["steps"] if item["node_id"] == "alert")
                assert step["output"]["status"] == "dry_run", step
                assert step["output"]["delivery_mode"] == "dry_run", step
                assert_secret_hygiene(step["output"], secret_url)

            preview = call(
                base,
                scoped("/api/nodes/notify/test"),
                method="POST",
                payload={
                    "workspace_id": WORKSPACE,
                    "channel": "slack",
                    "title": "Preview {{prompt}}",
                    "message": "Body {{prompt}}",
                    "severity": "info",
                    "webhook_url_env": WEBHOOK_ENV,
                    "dry_run": True,
                    "input": {"prompt": "payload"},
                },
            )
            assert preview["ok"] is True, preview
            assert preview["status"] == "dry_run", preview
            assert preview["payload"]["blocks"], preview
            assert_secret_hygiene(preview, secret_url)

            HookHandler.received.clear()
            publish(
                base,
                notify_workflow(
                    "phase26-webhook-live",
                    {
                        "channel": "webhook",
                        "title": "Live webhook",
                        "message": "Dispatch {{prompt}}",
                        "severity": "error",
                        "webhook_url_env": WEBHOOK_ENV,
                        "dry_run": False,
                    },
                ),
            )
            _, live = run_workflow(base, "phase26-webhook-live", {"prompt": "live"})
            assert live["state"] == "succeeded", live
            live_step = next(step for step in live["steps"] if step["node_id"] == "alert")
            assert live_step["output"]["status"] == "delivered", live_step
            assert live_step["output"]["response_status"] == 200, live_step
            assert HookHandler.received, HookHandler.received
            assert_secret_hygiene(live, secret_url)
            assert_secret_hygiene(live_step["output"], secret_url)

            missing = call(
                base,
                scoped("/api/nodes/notify/test"),
                method="POST",
                payload={
                    "workspace_id": WORKSPACE,
                    "channel": "webhook",
                    "title": "Missing env",
                    "message": "Should fail",
                    "severity": "error",
                    "webhook_url_env": MISSING_ENV,
                    "dry_run": False,
                    "input": {"prompt": "missing"},
                },
            )
            assert missing["ok"] is False, missing
            assert MISSING_ENV in (missing.get("error") or ""), missing
            assert_secret_hygiene(missing, secret_url)

            listed = call(base, scoped("/api/notifications"))
            assert listed["unread_count"] >= 1, listed
            assert listed["notifications"], listed
            assert_secret_hygiene(listed, secret_url)
            first = listed["notifications"][0]
            marked = call(base, f"/api/notifications/{first['id']}/read", method="POST", payload={})
            assert marked["read_at"], marked
            unread = call(base, scoped("/api/notifications?unread_only=true"))
            assert all(item.get("read_at") is None for item in unread["notifications"]), unread
            call(base, scoped("/api/notifications/read-all"), method="POST", payload={})
            cleared = call(base, scoped("/api/notifications?unread_only=true"))
            assert cleared["unread_count"] == 0, cleared

            publish(base, set_workflow("phase26-compare-a", "alpha"))
            publish(base, set_workflow("phase26-compare-b", "beta"))
            run_a, finished_a = run_workflow(base, "phase26-compare-a", {"prompt": "one"})
            time.sleep(0.05)
            run_b, finished_b = run_workflow(base, "phase26-compare-b", {"prompt": "two"})
            assert finished_a["state"] == "succeeded" and finished_b["state"] == "succeeded"
            compared = call(base, f"/api/runs/compare?run_a={run_a}&run_b={run_b}")
            assert compared["summary"]["status_a"] == "succeeded", compared
            assert compared["summary"]["changed_nodes_count"] >= 1, compared
            result = next(node for node in compared["nodes"] if node["node_id"] == "result")
            assert result["diff_status"] == "changed", result
            assert result["diff_snippet"], result
            assert "alpha" in json.dumps(result["output_a"]), result
            assert "beta" in json.dumps(result["output_b"]), result

            live_graph = notify_workflow(
                "phase26-preflight",
                {
                    "channel": "slack",
                    "title": "Live slack",
                    "message": "Needs env",
                    "severity": "warning",
                    "webhook_url_env": MISSING_ENV,
                    "dry_run": False,
                },
            )
            report = call(
                base,
                "/api/workflows/preflight",
                method="POST",
                payload={"workspace_id": WORKSPACE, "graph": live_graph},
            )
            assert any(
                check["code"] == "notify_env_missing" and check["severity"] == "warn"
                for check in report["checks"]
            ), report
            assert_secret_hygiene(report, secret_url)

            generated = call(
                base,
                "/api/workflows/generate",
                method="POST",
                payload={
                    "workspace_id": WORKSPACE,
                    "prompt": "Quando chegar um alerta, notificar no Slack",
                    "mode": "replace",
                },
            )
            assert any(node["kind"] == "notify" for node in generated["workflow"]["nodes"]), generated

            templates = call(base, "/api/workflow-templates")
            assert any(item["id"] == "alert-triage-automation" for item in templates)
            instantiated = call(
                base,
                scoped("/api/workflow-templates/alert-triage-automation/instantiate"),
                method="POST",
                status=201,
                payload={},
            )
            created = instantiated["workflow"]["workflow"]
            assert created["schema_version"] == 23, created
            assert any(node["kind"] == "notify" for node in created["nodes"]), created

            schema22 = {
                "schema_version": 22,
                "id": "phase26-legacy-media",
                "name": "Legacy media",
                "permission_mode": "full_access",
                "nodes": [
                    {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
                    {
                        "id": "media",
                        "kind": "media",
                        "media": {"mode": "extract_text", "max_chars": 1200},
                    },
                ],
                "edges": [{"from": "start", "from_port": "main", "to": "media", "to_port": "main"}],
            }
            publish(base, schema22)

        dumped = sqlite3.connect(db).execute("SELECT payload_json, error_message, title, message FROM notifications").fetchall()
        blob = json.dumps(dumped)
        assert secret_url not in blob, blob
        assert "phase26-secret-token" not in blob, blob

    hook.shutdown()


if __name__ == "__main__":
    main()
