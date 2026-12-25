"""Exercise workspace files, schema-22 media nodes, and attachment runs."""

import base64
import json
import time
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary

WORKSPACE = "phase25-lab"
PNG_1X1 = base64.b64decode(
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=="
)


def scoped(path, workspace_id=WORKSPACE):
    join = "&" if "?" in path else "?"
    return f"{path}{join}workspace_id={workspace_id}"


def call(base, path, *, method="GET", payload=None, status=200, timeout=20, raw=False):
    body = None if payload is None else json.dumps(payload).encode()
    headers = {"Content-Type": "application/json"} if body is not None else {}
    try:
        response = urlopen(Request(base + path, body, headers, method=method), timeout=timeout)
    except HTTPError as error:
        response = error
    with response:
        data = response.read()
        if isinstance(status, (list, tuple, set)):
            assert response.status in status, (path, response.status, status, data)
        else:
            assert response.status == status, (path, response.status, status, data)
        if raw or not data or response.headers.get_content_type() != "application/json":
            return data, response
        return json.loads(data)


def wait_run(base, run_id, wanted, timeout=16):
    deadline = time.time() + timeout
    run = None
    while time.time() < deadline:
        run = call(base, f"/api/runs/{run_id}")
        if run["state"] in wanted:
            return run
        time.sleep(0.05)
    raise AssertionError(run)


def upload(base, filename, content, mime):
    encoded = base64.b64encode(content if isinstance(content, bytes) else content.encode()).decode()
    return call(
        base,
        scoped("/api/files/upload"),
        method="POST",
        payload={
            "workspace_id": WORKSPACE,
            "filename": filename,
            "mime_type": mime,
            "content_base64": encoded,
        },
    )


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


def media_workflow(workflow_id, file_id, mode):
    return {
        "schema_version": 22,
        "id": workflow_id,
        "name": "Phase 25 media",
        "permission_mode": "full_access",
        "nodes": [
            {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
            {
                "id": "media",
                "kind": "media",
                "media": {"file_id": file_id, "mode": mode, "max_chars": 12000},
            },
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "media", "to_port": "main"}],
    }


def triage_workflow(workflow_id, file_id):
    return {
        "schema_version": 22,
        "id": workflow_id,
        "name": "Phase 25 triage",
        "permission_mode": "full_access",
        "nodes": [
            {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
            {
                "id": "media",
                "kind": "media",
                "media": {"file_id": file_id, "mode": "extract_text", "max_chars": 12000},
            },
            {
                "id": "filter",
                "kind": "guardrail",
                "guardrail": {"redact_pii": True, "action": "redact"},
            },
            {
                "id": "route",
                "kind": "router",
                "router": {
                    "strategy": "fallback_chain",
                    "provider_chain": ["llama-local"],
                    "prompt": "Triage {{text}}",
                },
                "pin_enabled": True,
                "pinned_output": {"reply": "triaged media context"},
            },
        ],
        "edges": [
            {"from": "start", "from_port": "main", "to": "media", "to_port": "main"},
            {"from": "media", "from_port": "main", "to": "filter", "to_port": "main"},
            {"from": "filter", "from_port": "main", "to": "route", "to_port": "main"},
        ],
    }


def main():
    binary = test_binary()
    with TemporaryDirectory() as tmp:
        db = Path(tmp) / "phase25.sqlite"
        with launch(binary, db) as base:
            call(
                base,
                "/api/workspaces",
                method="POST",
                status=201,
                payload={"id": WORKSPACE, "name": "Phase 25 Lab"},
            )

            txt = upload(base, "notes.txt", "Phase 25 document about invoices.\nSecond line.", "text/plain")
            csv = upload(base, "rows.csv", "name,role\nAda,scientist\nLinus,engineer\n", "text/csv")
            js = upload(base, "payload.json", '[{"id":1},{"id":2}]', "application/json")
            png = upload(base, "dot.png", PNG_1X1, "image/png")
            assert txt["file"]["kind"] == "document", txt
            assert csv["extracted_meta"]["row_count"] == 2, csv
            assert js["extracted_meta"]["row_count"] == 2, js
            assert png["file"]["kind"] == "image", png
            assert png["extracted_meta"]["width"] == 1, png

            listed = call(base, scoped("/api/files"))
            assert len(listed) >= 4, listed
            images = call(base, scoped("/api/files?kind=image"))
            assert all(item["kind"] == "image" for item in images), images

            detail = call(base, scoped(f"/api/files/{png['id']}?include_data_uri=1"))
            assert detail["extracted_text"], detail
            assert detail["base64_data_uri"].startswith("data:image/png;base64,"), detail

            raw, response = call(base, scoped(f"/api/files/{txt['id']}/raw"), raw=True)
            assert b"Phase 25 document" in raw, raw
            assert "text/plain" in response.headers.get_content_type()

            call(
                base,
                scoped("/api/files/upload"),
                method="POST",
                status=400,
                payload={
                    "workspace_id": WORKSPACE,
                    "filename": "../etc/passwd",
                    "mime_type": "text/plain",
                    "content_base64": base64.b64encode(b"nope").decode(),
                },
            )
            huge = base64.b64encode(b"x" * (10 * 1024 * 1024 + 8)).decode()
            call(
                base,
                scoped("/api/files/upload"),
                method="POST",
                status=400,
                payload={
                    "workspace_id": WORKSPACE,
                    "filename": "huge.txt",
                    "mime_type": "text/plain",
                    "content_base64": huge,
                },
            )

            preview = call(
                base,
                scoped("/api/nodes/media/test"),
                method="POST",
                payload={
                    "workspace_id": WORKSPACE,
                    "file_id": csv["id"],
                    "mode": "parse_table",
                    "max_chars": 12000,
                },
            )
            assert preview["ok"] is True, preview
            assert preview["output"]["records"], preview

            publish(base, media_workflow("phase25-extract", txt["id"], "extract_text"))
            _, extracted = run_workflow(base, "phase25-extract", {"prompt": "read file"})
            assert extracted["state"] == "succeeded", extracted
            media_step = next(step for step in extracted["steps"] if step["node_id"] == "media")
            assert "Phase 25 document" in media_step["output"]["text"], media_step

            publish(base, media_workflow("phase25-table", csv["id"], "parse_table"))
            _, table = run_workflow(base, "phase25-table", {"prompt": "parse csv"})
            table_step = next(step for step in table["steps"] if step["node_id"] == "media")
            assert table_step["output"]["records"][0]["name"] == "Ada", table_step

            publish(base, media_workflow("phase25-vision", png["id"], "vision_payload"))
            _, vision = run_workflow(base, "phase25-vision", {"prompt": "see image"})
            vision_step = next(step for step in vision["steps"] if step["node_id"] == "media")
            assert vision_step["output"]["vision_block"]["file_id"] == png["id"], vision_step

            ingest = media_workflow("phase25-ingest", txt["id"], "ingest_knowledge")
            ingest["nodes"][1]["media"]["knowledge_collection"] = "phase25"
            publish(base, ingest)
            _, ingested = run_workflow(base, "phase25-ingest", {"prompt": "ingest"})
            ingest_step = next(step for step in ingested["steps"] if step["node_id"] == "media")
            assert ingest_step["output"]["ingested_doc_id"], ingest_step
            hits = call(
                base,
                scoped("/api/knowledge/search"),
                method="POST",
                payload={"query": "invoices", "top_k": 5},
            )
            assert hits["count"] >= 1, hits

            publish(base, triage_workflow("phase25-triage", txt["id"]))
            _, triage = run_workflow(base, "phase25-triage", {"prompt": "triage document"})
            assert triage["state"] == "succeeded", triage

            publish(base, media_workflow("phase25-attach", txt["id"], "extract_text"))
            attached = media_workflow("phase25-runtime-attach", txt["id"], "extract_text")
            attached["nodes"][1]["media"].pop("file_id")
            publish(base, attached)
            _, runtime = run_workflow(
                base,
                "phase25-runtime-attach",
                {"prompt": "use attachment", "attachments": [{"file_id": csv["id"]}]},
            )
            runtime_step = next(step for step in runtime["steps"] if step["node_id"] == "media")
            assert runtime_step["output"]["file_id"] == csv["id"], runtime_step

            call(
                base,
                scoped("/api/workflows/phase25-triage/publish"),
                method="POST",
                status=201,
                payload={
                    "slug": "phase25-triage",
                    "title": "Phase 25 Triage",
                    "description": "Document triage",
                    "mode": "chat",
                },
            )
            published = call(
                base,
                "/api/run/phase25-triage",
                method="POST",
                payload={"prompt": "triage attached", "attachments": [{"file_id": txt["id"]}]},
            )
            assert published["ok"] is True, published

            generated = call(
                base,
                "/api/workflows/generate",
                method="POST",
                payload={
                    "workspace_id": WORKSPACE,
                    "prompt": "Extraia o PDF e a imagem com vision e um CSV",
                    "mode": "replace",
                },
            )
            assert any(node["kind"] == "media" for node in generated["workflow"]["nodes"]), generated

            templates = call(base, "/api/workflow-templates")
            assert any(item["id"] == "document-vision-triage-pipeline" for item in templates)
            instantiated = call(
                base,
                scoped("/api/workflow-templates/document-vision-triage-pipeline/instantiate"),
                method="POST",
                status=201,
                payload={},
            )
            created = instantiated["workflow"]["workflow"]
            assert created["schema_version"] == 22, created
            assert any(node["kind"] == "media" for node in created["nodes"]), created

            call(base, scoped(f"/api/files/{txt['id']}"), method="DELETE", status=204)
            remaining = call(base, scoped("/api/files"))
            assert all(item["id"] != txt["id"] for item in remaining), remaining
            call(base, scoped(f"/api/files/{txt['id']}"), status=404)


if __name__ == "__main__":
    main()
