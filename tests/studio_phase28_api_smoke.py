"""Exercise schema-25 web_extract nodes, SSRF guards, knowledge ingest, and preflight."""

import json
import os
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary

WORKSPACE = "phase28-lab"
PAGE = """<!doctype html>
<html>
  <head>
    <title>Phase 28 Reader</title>
    <meta name="description" content="Studio web extract fixture">
    <meta property="og:title" content="Phase 28 Reader">
    <link rel="canonical" href="https://example.com/phase28">
  </head>
  <body>
    <nav>Skip nav</nav>
    <article class="content" id="main">
      <h1>Research Digest</h1>
      <p>Clean markdown from a web page feeds the knowledge base.</p>
      <ul><li>First finding</li><li>Second finding</li></ul>
      <p>See <a href="/docs">Docs</a> and <a href="https://example.com/about">About</a>.</p>
      <pre><code>print("ok")</code></pre>
    </article>
    <footer>Skip footer</footer>
    <script>window.secret = true</script>
  </body>
</html>
"""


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


def extract_workflow(workflow_id, binding, schema=25):
    return {
        "schema_version": schema,
        "id": workflow_id,
        "name": "Phase 28 extract",
        "permission_mode": "full_access",
        "nodes": [
            {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
            {"id": "reader", "kind": "web_extract", "web_extract": binding},
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "reader", "to_port": "main"}],
    }


class PageHandler(BaseHTTPRequestHandler):
    def do_GET(self):
        body = PAGE.encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, format, *args):
        return


def extract_step(run):
    return next(step for step in run["steps"] if step["node_id"] == "reader")


def main():
    binary = test_binary()
    with TemporaryDirectory() as tmp:
        db = Path(tmp) / "phase28.sqlite"
        with launch(binary, db) as base:
            call(
                base,
                "/api/workspaces",
                method="POST",
                status=201,
                payload={"id": WORKSPACE, "name": "Phase 28 Lab"},
            )

            for mode, needle in (
                ("markdown", "Research Digest"),
                ("text", "Clean markdown"),
                ("links", "https://example.com/about"),
                ("metadata", "Studio web extract fixture"),
            ):
                result = call(
                    base,
                    scoped("/api/nodes/web_extract/test"),
                    method="POST",
                    payload={
                        "workspace_id": WORKSPACE,
                        "html_input": PAGE,
                        "mode": mode,
                        "selector": "article",
                        "max_chars": 12000,
                    },
                )
                assert result["ok"] is True, result
                blob = json.dumps(result)
                assert needle in blob, (mode, result)
                if mode == "markdown":
                    assert result["title"] == "Phase 28 Reader", result
                    assert result["link_count"] >= 2, result
                    assert "Skip nav" not in (result.get("markdown") or ""), result
                    assert "window.secret" not in blob, result

            blocked_loopback = call(
                base,
                scoped("/api/nodes/web_extract/test"),
                method="POST",
                payload={"workspace_id": WORKSPACE, "url": "http://127.0.0.1:9/secret", "mode": "markdown"},
            )
            assert blocked_loopback["ok"] is False, blocked_loopback
            blocked_meta = call(
                base,
                scoped("/api/nodes/web_extract/test"),
                method="POST",
                payload={
                    "workspace_id": WORKSPACE,
                    "url": "http://169.254.169.254/latest/meta-data",
                    "mode": "markdown",
                },
            )
            assert blocked_meta["ok"] is False, blocked_meta

            empty = call(
                base,
                scoped("/api/nodes/web_extract/test"),
                method="POST",
                payload={"workspace_id": WORKSPACE, "mode": "markdown"},
            )
            assert empty["ok"] is False, empty

            workflow = extract_workflow(
                "phase28-inline",
                {
                    "html_input": PAGE,
                    "mode": "markdown",
                    "selector": "article",
                    "auto_ingest_knowledge": True,
                    "knowledge_collection": "web-research",
                },
            )
            publish(base, workflow)
            _, ran = run_workflow(base, "phase28-inline", {"prompt": "digest"})
            assert ran["state"] == "succeeded", ran
            step = extract_step(ran)
            assert step["output"]["ok"] is True, step
            assert step["output"]["title"] == "Phase 28 Reader", step
            assert "Research Digest" in step["output"]["markdown"], step
            assert step["output"]["ingested_doc_id"], step
            found = call(
                base,
                scoped("/api/knowledge/search"),
                method="POST",
                payload={"query": "Research Digest knowledge", "top_k": 5},
            )
            assert found["count"] >= 1, found

            preflight = call(
                base,
                "/api/workflows/preflight",
                method="POST",
                payload={
                    "workspace_id": WORKSPACE,
                    "graph": extract_workflow(
                        "phase28-empty",
                        {"mode": "markdown", "url": "", "max_chars": 12000},
                    ),
                },
            )
            codes = {item["code"] for item in preflight["checks"]}
            assert "web_extract_source_missing" in codes, preflight

            templates = call(base, "/api/workflow-templates")
            assert any(item["id"] == "web-research-digest-agent" for item in templates)
            instantiated = call(
                base,
                scoped("/api/workflow-templates/web-research-digest-agent/instantiate"),
                method="POST",
                status=201,
                payload={},
            )
            created = instantiated["workflow"]["workflow"]
            assert created["schema_version"] == 25, created
            reader = next(node for node in created["nodes"] if node["id"] == "reader")
            router = next(node for node in created["nodes"] if node["id"] == "digest")
            assert reader["web_extract"]["url"] == "{{input.url}}" and not reader["web_extract"].get("html_input")
            assert not router.get("pin_enabled") and not router.get("pinned_output")
            # Phase 90's smoke exercises this actual live template against a local page and model.

            generated = call(
                base,
                "/api/workflows/generate",
                method="POST",
                payload={
                    "workspace_id": WORKSPACE,
                    "prompt": "Scrape a URL and summarize the web page",
                    "mode": "replace",
                },
            )
            assert any(node["kind"] == "web_extract" for node in generated["workflow"]["nodes"]), generated
            generated_pt = call(
                base,
                "/api/workflows/generate",
                method="POST",
                payload={
                    "workspace_id": WORKSPACE,
                    "prompt": "Quero raspar um site e fazer pesquisa web da página web",
                    "mode": "replace",
                },
            )
            assert any(node["kind"] == "web_extract" for node in generated_pt["workflow"]["nodes"]), generated_pt

            schema24 = {
                "schema_version": 24,
                "id": "phase28-legacy-cache",
                "name": "Legacy cache",
                "permission_mode": "full_access",
                "nodes": [
                    {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
                    {
                        "id": "cache",
                        "kind": "cache",
                        "cache": {
                            "mode": "get",
                            "namespace": "default",
                            "key_template": "{{input.query}}",
                            "ttl_seconds": 60,
                        },
                    },
                ],
                "edges": [{"from": "start", "from_port": "main", "to": "cache", "to_port": "main"}],
            }
            publish(base, schema24)

        os.environ["REDDINGTON_ALLOW_LOCAL_WEB_EXTRACT"] = "1"
        db_local = Path(tmp) / "phase28-local.sqlite"
        server = ThreadingHTTPServer(("127.0.0.1", 0), PageHandler)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            local_url = f"http://127.0.0.1:{server.server_address[1]}/page"
            with launch(binary, db_local) as base:
                call(
                    base,
                    "/api/workspaces",
                    method="POST",
                    status=201,
                    payload={"id": WORKSPACE, "name": "Phase 28 Lab"},
                )
                fetched = call(
                    base,
                    scoped("/api/nodes/web_extract/test"),
                    method="POST",
                    payload={
                        "workspace_id": WORKSPACE,
                        "url": local_url,
                        "mode": "markdown",
                        "selector": "#main",
                    },
                )
                assert fetched["ok"] is True, fetched
                assert fetched["title"] == "Phase 28 Reader", fetched
                workflow = extract_workflow(
                    "phase28-local",
                    {"url": local_url, "mode": "links", "max_chars": 12000},
                )
                publish(base, workflow)
                _, ran = run_workflow(base, "phase28-local", {})
                assert ran["state"] == "succeeded", ran
                step = extract_step(ran)
                assert step["output"]["link_count"] >= 1, step
        finally:
            server.shutdown()
            os.environ.pop("REDDINGTON_ALLOW_LOCAL_WEB_EXTRACT", None)


if __name__ == "__main__":
    main()
