"""Exercise Studio checkpoint, teleport, and Side Chat endpoints."""

import json
import time
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary
from stand_in_model import REPLY, serving


def call(base, path, *, method="GET", payload=None, status=200):
    body = None if payload is None else json.dumps(payload).encode()
    headers = {"Content-Type": "application/json"} if body is not None else {}
    try:
        response = urlopen(Request(base + path, body, headers, method=method), timeout=8)
    except HTTPError as error:
        response = error
    with response:
        raw = response.read()
        assert response.status == status, (path, response.status, status, raw)
        if not raw or response.headers.get_content_type() != "application/json":
            return raw
        return json.loads(raw) if raw else None


def workflow(mode):
    return {
        "schema_version": 10,
        "id": "studio-checkpoint",
        "name": "Studio checkpoint",
        "permission_mode": mode,
        "nodes": [
            {"id": "start", "kind": "manual"},
            {
                "id": "save",
                "kind": "checkpoint",
                "checkpoint": {"label": "mid-session", "action": "save"},
            },
        ],
        "edges": [
            {"from": "start", "from_port": "main", "to": "save", "to_port": "main"}
        ],
    }


def main():
    binary = test_binary()
    with TemporaryDirectory() as directory:
        with serving() as model, launch(binary, Path(directory) / "session.sqlite") as base:
            call(base, "/api/model-providers", method="POST", status=201, payload={
                "id": "session-model", "name": "Session model", "kind": "openai_compatible", "classification": "standard",
                "locality": "local", "model_id": "stand-in", "base_url": model, "enabled": True})
            call(
                base,
                "/api/model-providers",
                method="POST",
                status=201,
                payload={
                    "id": "openrouter",
                    "name": "OpenRouter",
                    "kind": "openai_compatible",
                    "classification": "standard",
                    "locality": "cloud",
                    "model_id": "openai/gpt-4o-mini",
                    "base_url": "https://openrouter.ai/api/v1",
                    "api_key_env": "OPENROUTER_API_KEY",
                    "enabled": True,
                },
            )
            call(
                base,
                "/api/model-providers",
                method="POST",
                status=201,
                payload={
                    "id": "ollama",
                    "name": "Local Ollama",
                    "kind": "openai_compatible",
                    "classification": "abliterated",
                    "locality": "local",
                    "model_id": "llama3.2",
                    "base_url": "http://127.0.0.1:11434/v1",
                    "enabled": True,
                },
            )
            saved = call(
                base,
                "/api/workflows",
                method="POST",
                status=201,
                payload={"workflow": workflow("full_access"), "expected_revision": None},
            )
            assert saved["workflow"]["schema_version"] == 10
            started = call(
                base,
                "/api/runs",
                method="POST",
                status=202,
                payload={
                    "workflow_id": "studio-checkpoint",
                    "input": {"prompt": "pause here"},
                },
            )
            # The worker is asynchronous: a tight count of HTTP polls can
            # expire before the leased checkpoint executes on a busy runner.
            deadline = time.monotonic() + 10
            run = None
            while time.monotonic() < deadline:
                run = call(base, f"/api/runs/{started['run_id']}")
                if run["state"] in {"succeeded", "dead_letter", "cancelled"}:
                    break
                time.sleep(0.05)
            assert run is not None and run["state"] == "succeeded", run
            listed = call(base, "/api/checkpoints")
            assert listed, listed
            checkpoint = listed[0]
            assert checkpoint["label"] == "mid-session"
            created = call(
                base,
                "/api/checkpoints",
                method="POST",
                status=201,
                payload={
                    "label": "cloud pause",
                    "workflow_id": "studio-checkpoint",
                    "provider_id": "openrouter",
                    "permission_mode": "manual",
                    "state": {"prompt": "pause here"},
                    "chat_summary": "Paused on the cloud model.",
                },
            )
            teleported = call(
                base,
                f"/api/checkpoints/{created['id']}/teleport",
                method="POST",
                payload={
                    "provider_id": "ollama",
                    "classification": "abliterated",
                    "locality": "local",
                    "label": "local resume",
                },
            )
            assert teleported["checkpoint"]["parent_checkpoint_id"] == created["id"]
            assert teleported["checkpoint"]["provider_id"] == "ollama"
            assert teleported["checkpoint"]["permission_mode"] == "manual"
            bundle = call(base, f"/api/checkpoints/{teleported['checkpoint']['id']}/export")
            encoded = json.dumps(bundle)
            assert bundle["kind"] == "reddington.teleport"
            assert "sk-" not in encoded
            assert "api_key=" not in encoded.lower()
            imported = call(
                base,
                "/api/checkpoints/import",
                method="POST",
                status=201,
                payload=bundle,
            )
            assert imported["label"] == "local resume"
            thread = call(
                base,
                "/api/side-chat/threads",
                method="POST",
                status=201,
                payload={
                    "title": "Explore later",
                    "workflow_id": "studio-checkpoint",
                    "session_id": "studio",
                },
            )
            turn = call(
                base,
                f"/api/side-chat/threads/{thread['id']}/messages",
                method="POST",
                status=201,
                payload={"content": "What if we used a local model?", "role": "user"},
            )
            assert turn["assistant"]["content"] == REPLY and turn["provider_id"] == "session-model", turn
            after = call(base, f"/api/runs/{started['run_id']}")
            assert after["output"] == run["output"]
            promoted = call(
                base,
                f"/api/side-chat/threads/{thread['id']}/promote",
                method="POST",
                payload={
                    "target": "memory",
                    "namespace": "studio",
                    "key": "side-note",
                    "message_id": turn["assistant"]["id"],
                },
            )
            assert promoted["memory_id"] == "workspace:studio:side-note"
            memory = call(base, "/api/workspace-memory")
            assert any(entry["key"] == "side-note" for entry in memory)
            navigator = call(base, "/api/navigator")
            assert navigator["checkpoints"]
            print("session teleport and side chat api smoke passed")


if __name__ == "__main__":
    main()
