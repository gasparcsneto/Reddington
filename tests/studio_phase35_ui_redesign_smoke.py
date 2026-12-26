"""Verify the Phase 35 clean N8N-style Studio shell and health phase."""

import json
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, max_schema, test_binary


def call(base, path, *, method="GET", payload=None, status=200, timeout=20):
    body = None if payload is None else json.dumps(payload).encode()
    headers = {"Content-Type": "application/json"} if body is not None else {}
    try:
        response = urlopen(Request(base + path, body, headers, method=method), timeout=timeout)
    except HTTPError as error:
        response = error
    with response:
        raw = response.read()
        assert response.status == status, (path, response.status, status, raw)
        content_type = response.headers.get_content_type()
        if not raw or content_type != "application/json":
            return raw
        return json.loads(raw)


def main():
    binary = test_binary()
    with TemporaryDirectory() as directory:
        db = Path(directory) / "phase35.sqlite"
        with launch(binary, db) as base:
            html = call(base, "/").decode()
            for needle in [
                "What happens next?",
                'id="node-drawer"',
                'id="studio-rail"',
                'id="node-editor-modal"',
                "Back to canvas",
                "Execute workflow",
                'class="masthead n8n-header"',
                'id="header-overflow-menu"',
                'id="canvas-logs-bar"',
                'id="node-palette-search"',
                'id="save"',
                'id="run"',
                "INPUT",
                "OUTPUT",
                "Parameters",
            ]:
                assert needle in html, needle
            css = call(base, "/n8n-shell.css").decode()
            assert ".studio-rail" in css, css[:200]
            assert "#ea4b3c" in css, css[:200]
            js = call(base, "/n8n-shell.js").decode()
            assert "openDrawer" in js, js[:200]
            health = call(base, "/api/system/health")
            assert health["schema_version"] == max_schema(), health
            assert health["studio_phase"] == 35, health
            assert health["node_kind_count"] == 28 or len(health.get("node_kinds", [])) == 28, health
            preview = call(
                base,
                "/api/expressions/preview",
                method="POST",
                payload={"template": "Hello {{input.name}}", "context": {"input": {"name": "Studio"}}},
            )
            assert preview["rendered"], preview

    print(json.dumps({"studio_phase35_ui_redesign": "passed"}))


if __name__ == "__main__":
    main()
