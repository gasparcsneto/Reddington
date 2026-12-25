"""Exercise published workflow apps, OpenAI-compatible APIs, auth, and runner pages."""

import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary

WORKSPACE = "phase16-lab"
OTHER = "phase16-other"
SLUG = "phase16-echo"
AUTH_SLUG = "phase16-secure"
AUTH_ENV = "REDDINGTON_PHASE16_TOKEN"
AUTH_TOKEN = "phase16-runner-token-value"
SECRET = "sk-phase16-secret-token"


def scoped(path, workspace_id=WORKSPACE):
    join = "&" if "?" in path else "?"
    return f"{path}{join}workspace_id={workspace_id}"


def call(base, path, *, method="GET", payload=None, status=200, timeout=20, headers=None, raw=False):
    body = None if payload is None else json.dumps(payload).encode()
    request_headers = {"Content-Type": "application/json"} if body is not None else {}
    if headers:
        request_headers.update(headers)
    try:
        response = urlopen(Request(base + path, body, request_headers, method=method), timeout=timeout)
    except HTTPError as error:
        response = error
    with response:
        raw_body = response.read()
        if isinstance(status, (list, tuple, set)):
            assert response.status in status, (path, response.status, status, raw_body)
        else:
            assert response.status == status, (path, response.status, status, raw_body)
        if raw or not raw_body or response.headers.get_content_type() != "application/json":
            return raw_body
        return json.loads(raw_body)


def assert_secret_hygiene(payload):
    encoded = payload if isinstance(payload, str) else json.dumps(payload)
    assert "sk-" not in encoded, encoded
    assert SECRET not in encoded, encoded
    assert AUTH_TOKEN not in encoded, encoded
    assert "api_key=" not in encoded.lower(), encoded
    assert "Bearer " not in encoded, encoded


def echo_workflow(workflow_id, *, pin=False):
    node = {
        "id": "shape",
        "kind": "transform",
        "transform": {
            "operation": "template",
            "template": "Echo: {{input.prompt}}",
            "output_field": "transformed",
        },
    }
    if pin:
        node["pin_enabled"] = True
        node["pinned_output"] = {"transformed": "pinned phase16 output"}
    return {
        "schema_version": 14,
        "id": workflow_id,
        "name": workflow_id,
        "permission_mode": "full_access",
        "nodes": [
            {"id": "start", "kind": "manual"},
            node,
        ],
        "edges": [
            {"from": "start", "from_port": "main", "to": "shape", "to_port": "main"},
        ],
    }


def main():
    binary = test_binary()
    previous = os.environ.get(AUTH_ENV)
    os.environ[AUTH_ENV] = AUTH_TOKEN
    try:
        with TemporaryDirectory() as directory:
            with launch(binary, Path(directory) / "phase16.sqlite") as base:
                call(
                    base,
                    "/api/workspaces",
                    method="POST",
                    status=201,
                    payload={"id": WORKSPACE, "name": "Phase 16 lab"},
                )
                call(
                    base,
                    "/api/workspaces",
                    method="POST",
                    status=201,
                    payload={"id": OTHER, "name": "Phase 16 other"},
                )
                call(
                    base,
                    scoped("/api/workflows"),
                    method="POST",
                    status=201,
                    payload={"workflow": echo_workflow("phase16-echo"), "expected_revision": None},
                )
                call(
                    base,
                    scoped("/api/workflows"),
                    method="POST",
                    status=201,
                    payload={"workflow": echo_workflow("phase16-secure"), "expected_revision": None},
                )
                rejected = call(
                    base,
                    scoped("/api/workflows/phase16-echo/publish"),
                    method="POST",
                    status=400,
                    payload={
                        "slug": SLUG,
                        "title": "Echo app",
                        "mode": "chat",
                        "auth_env_var": SECRET,
                    },
                )
                assert_secret_hygiene(rejected)
                published = call(
                    base,
                    scoped("/api/workflows/phase16-echo/publish"),
                    method="POST",
                    status=201,
                    payload={
                        "slug": SLUG,
                        "title": "Echo app",
                        "description": "Deterministic transform runner",
                        "mode": "chat",
                        "input_schema": {"fields": [{"name": "prompt", "label": "Prompt"}]},
                    },
                )
                assert published["slug"] == SLUG, published
                assert published["invocation_count"] == 0, published
                assert_secret_hygiene(published)
                listed = call(base, scoped("/api/published"))
                assert any(item["slug"] == SLUG for item in listed), listed
                isolated = call(base, scoped("/api/published", OTHER))
                assert isolated == []
                models = call(base, "/v1/models")
                assert models["object"] == "list", models
                assert any(item["id"] == f"reddington/{SLUG}" and item["owned_by"] == "reddington" for item in models["data"]), models
                ran = call(
                    base,
                    f"/api/run/{SLUG}",
                    method="POST",
                    payload={"prompt": "hello studio"},
                )
                assert ran["ok"] is True, ran
                assert ran["slug"] == SLUG, ran
                assert ran["status"] == "succeeded", ran
                assert "hello studio" in json.dumps(ran["output"]), ran
                assert ran["duration_ms"] >= 0, ran
                assert_secret_hygiene(ran)
                listed = call(base, scoped("/api/published"))
                current = next(item for item in listed if item["slug"] == SLUG)
                assert current["invocation_count"] == 1, current
                completion = call(
                    base,
                    "/v1/chat/completions",
                    method="POST",
                    payload={
                        "model": f"reddington/{SLUG}",
                        "messages": [
                            {"role": "system", "content": "Be concise."},
                            {"role": "user", "content": "openai prompt"},
                        ],
                    },
                )
                assert completion["object"] == "chat.completion", completion
                assert completion["model"] == f"reddington/{SLUG}", completion
                assert completion["choices"][0]["index"] == 0, completion
                assert completion["choices"][0]["message"]["role"] == "assistant", completion
                assert completion["choices"][0]["finish_reason"] == "stop", completion
                assert "openai prompt" in completion["choices"][0]["message"]["content"], completion
                assert completion["reddington_run_id"], completion
                assert_secret_hygiene(completion)
                listed = call(base, scoped("/api/published"))
                current = next(item for item in listed if item["slug"] == SLUG)
                assert current["invocation_count"] == 2, current
                runner = call(base, f"/app/{SLUG}", raw=True)
                html = runner.decode()
                assert "Echo app" in html, html
                assert f'data-slug="{SLUG}"' in html, html
                assert "/api/run/" in html or "app-runner.js" in html, html
                assert SECRET not in html and AUTH_TOKEN not in html and "sk-" not in html

                secure = call(
                    base,
                    scoped("/api/workflows/phase16-secure/publish"),
                    method="POST",
                    status=201,
                    payload={
                        "slug": AUTH_SLUG,
                        "title": "Secure echo",
                        "mode": "form",
                        "auth_env_var": AUTH_ENV,
                    },
                )
                assert secure["auth_env_var"] == AUTH_ENV, secure
                assert secure["auth_required"] is True, secure
                assert_secret_hygiene(secure)
                denied = call(
                    base,
                    f"/api/run/{AUTH_SLUG}",
                    method="POST",
                    payload={"prompt": "nope"},
                    status=401,
                )
                assert_secret_hygiene(denied)
                wrong = call(
                    base,
                    f"/api/run/{AUTH_SLUG}",
                    method="POST",
                    payload={"prompt": "nope"},
                    status=401,
                    headers={"Authorization": "Bearer wrong-token"},
                )
                assert_secret_hygiene(wrong)
                allowed = call(
                    base,
                    f"/api/run/{AUTH_SLUG}",
                    method="POST",
                    payload={"prompt": "authorized"},
                    headers={"Authorization": f"Bearer {AUTH_TOKEN}"},
                )
                assert allowed["ok"] is True, allowed
                assert "authorized" in json.dumps(allowed["output"]), allowed
                chat_denied = call(
                    base,
                    "/v1/chat/completions",
                    method="POST",
                    payload={
                        "model": AUTH_SLUG,
                        "messages": [{"role": "user", "content": "secure"}],
                    },
                    status=401,
                )
                assert_secret_hygiene(chat_denied)
                chat_ok = call(
                    base,
                    "/v1/chat/completions",
                    method="POST",
                    payload={
                        "model": f"reddington/{AUTH_SLUG}",
                        "messages": [{"role": "user", "content": "secure"}],
                    },
                    headers={"Authorization": f"Bearer {AUTH_TOKEN}"},
                )
                assert chat_ok["object"] == "chat.completion", chat_ok
                assert "secure" in chat_ok["choices"][0]["message"]["content"], chat_ok

                call(
                    base,
                    scoped("/api/workflows/phase16-echo/publish"),
                    method="DELETE",
                    status=204,
                )
                call(base, f"/api/run/{SLUG}", method="POST", payload={"prompt": "gone"}, status=404)
                call(base, f"/app/{SLUG}", status=404, raw=True)
                listed = call(base, scoped("/api/published"))
                assert all(item["slug"] != SLUG for item in listed), listed
    finally:
        if previous is None:
            os.environ.pop(AUTH_ENV, None)
        else:
            os.environ[AUTH_ENV] = previous


if __name__ == "__main__":
    main()
