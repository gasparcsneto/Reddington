"""Exercise schema-26 data tables, data_table nodes, canvas groups, and preflight."""

import json
import time
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary

WORKSPACE = "phase29-lab"
IMPORT_WORKSPACE = "phase29-import"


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


def publish(base, workflow, expected_revision=None, status=201):
    return call(
        base,
        scoped("/api/workflows"),
        method="POST",
        payload={"workflow": workflow, "expected_revision": expected_revision},
        status=status,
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


def table_workflow(workflow_id, binding, schema=26, groups=None):
    workflow = {
        "schema_version": schema,
        "id": workflow_id,
        "name": "Phase 29 table",
        "permission_mode": "full_access",
        "nodes": [
            {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
            {"id": "crm", "kind": "data_table", "data_table": binding},
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "crm", "to_port": "main"}],
    }
    if groups is not None:
        workflow["groups"] = groups
    return workflow


def group_frame(group_id="group-store", title="Storage"):
    return {
        "id": group_id,
        "title": title,
        "color": "emerald",
        "x": 24,
        "y": 40,
        "width": 420,
        "height": 180,
    }


def main():
    binary = test_binary()
    with TemporaryDirectory() as tmp:
        db = Path(tmp) / "phase29.sqlite"
        with launch(binary, db) as base:
            call(
                base,
                "/api/workspaces",
                method="POST",
                status=201,
                payload={"id": WORKSPACE, "name": "Phase 29 Lab"},
            )
            call(
                base,
                "/api/workspaces",
                method="POST",
                status=201,
                payload={"id": IMPORT_WORKSPACE, "name": "Phase 29 Import"},
            )

            created = call(
                base,
                scoped("/api/tables"),
                method="POST",
                status=201,
                payload={
                    "workspace_id": WORKSPACE,
                    "name": "research_crm",
                    "description": "Phase 29 CRM",
                    "columns": [
                        {"name": "title", "type": "string"},
                        {"name": "url", "type": "string"},
                        {"name": "summary", "type": "string"},
                    ],
                },
            )
            assert created["name"] == "research_crm", created
            table_id = created["id"]

            listed = call(base, scoped("/api/tables"))
            assert any(item["id"] == table_id and item["row_count"] == 0 for item in listed["tables"]), listed

            inserted = call(
                base,
                f"/api/tables/{table_id}/rows",
                method="POST",
                status=201,
                payload={"row": {"title": "Acme Robotics", "url": "https://example.com/acme", "summary": "lead"}},
            )
            assert inserted["row"]["title"] == "Acme Robotics", inserted
            row_id = inserted["id"]

            queried = call(base, f"/api/tables/{table_id}/rows?filter_field=url&filter_value=https://example.com/acme")
            assert queried["count"] == 1, queried
            searched = call(base, f"/api/tables/{table_id}/rows?q=Acme")
            assert searched["count"] == 1, searched

            patched = call(
                base,
                f"/api/tables/{table_id}/rows/{row_id}",
                method="PATCH",
                payload={"row": {"summary": "updated lead"}},
            )
            assert patched["row"]["summary"] == "updated lead", patched

            csv_body = call(base, f"/api/tables/{table_id}/rows?format=csv")
            assert b"Acme Robotics" in csv_body, csv_body
            assert b"title" in csv_body, csv_body

            tested = call(
                base,
                scoped("/api/nodes/data_table/test"),
                method="POST",
                payload={
                    "workspace_id": WORKSPACE,
                    "apply": True,
                    "table_name": "research_crm",
                    "operation": "upsert",
                    "key_field": "url",
                    "record_template": {
                        "title": "{{input.title}}",
                        "url": "{{input.url}}",
                        "summary": "{{input.reply}}",
                    },
                    "input": {
                        "title": "Beta Labs",
                        "url": "https://example.com/beta",
                        "reply": "follow up",
                    },
                    "auto_create": True,
                },
            )
            assert tested["ok"] is True, tested
            assert tested["count"] == 1, tested
            assert tested["row"]["url"] == "https://example.com/beta", tested

            counted = call(
                base,
                scoped("/api/nodes/data_table/test"),
                method="POST",
                payload={
                    "workspace_id": WORKSPACE,
                    "apply": True,
                    "table_name": "research_crm",
                    "operation": "count",
                    "limit": 50,
                },
            )
            assert counted["ok"] is True and counted["count"] >= 2, counted

            queried_node = call(
                base,
                scoped("/api/nodes/data_table/test"),
                method="POST",
                payload={
                    "workspace_id": WORKSPACE,
                    "apply": True,
                    "table_name": "research_crm",
                    "operation": "query",
                    "filter_field": "url",
                    "filter_value": "https://example.com/beta",
                    "limit": 50,
                },
            )
            assert queried_node["ok"] is True and queried_node["count"] == 1, queried_node

            deleted_node = call(
                base,
                scoped("/api/nodes/data_table/test"),
                method="POST",
                payload={
                    "workspace_id": WORKSPACE,
                    "apply": True,
                    "table_name": "research_crm",
                    "operation": "delete",
                    "filter_field": "url",
                    "filter_value": "https://example.com/beta",
                    "limit": 50,
                },
            )
            assert deleted_node["ok"] is True and deleted_node["count"] == 1, deleted_node

            call(base, f"/api/tables/{table_id}/rows/{row_id}", method="DELETE")
            remaining = call(base, f"/api/tables/{table_id}/rows")
            assert remaining["count"] == 0, remaining

            insert_flow = table_workflow(
                "phase29-insert",
                {
                    "table_name": "node_crm",
                    "operation": "insert",
                    "record_template": {"title": "{{input.title}}", "url": "{{input.url}}"},
                    "auto_create": True,
                    "limit": 50,
                },
            )
            publish(base, insert_flow)
            _, inserted_run = run_workflow(
                base, "phase29-insert", {"title": "Gamma", "url": "https://example.com/gamma"}
            )
            assert inserted_run["state"] == "succeeded", inserted_run
            insert_step = next(step for step in inserted_run["steps"] if step["node_id"] == "crm")
            assert insert_step["output"]["ok"] is True, insert_step
            assert insert_step["output"]["operation"] == "insert", insert_step
            assert insert_step["output"]["count"] == 1, insert_step

            for operation, extra in (
                (
                    "upsert",
                    {
                        "key_field": "url",
                        "record_template": {
                            "title": "{{input.title}}",
                            "url": "{{input.url}}",
                            "summary": "again",
                        },
                    },
                ),
                ("query", {"filter_field": "url", "filter_value": "{{input.url}}", "limit": 50}),
                ("count", {"filter_field": "url", "filter_value": "{{input.url}}", "limit": 50}),
                (
                    "delete",
                    {
                        "key_field": "url",
                        "record_template": {"url": "{{input.url}}"},
                        "limit": 50,
                    },
                ),
            ):
                workflow_id = f"phase29-{operation}"
                binding = {
                    "table_name": "node_crm",
                    "operation": operation,
                    "auto_create": True,
                    "limit": 50,
                    **extra,
                }
                publish(base, table_workflow(workflow_id, binding))
                _, ran = run_workflow(
                    base, workflow_id, {"title": "Gamma 2", "url": "https://example.com/gamma"}
                )
                assert ran["state"] == "succeeded", (operation, ran)
                step = next(item for item in ran["steps"] if item["node_id"] == "crm")
                assert step["output"]["ok"] is True, (operation, step)
                assert step["output"]["operation"] == operation, (operation, step)
                if operation in {"query", "count", "upsert"}:
                    assert step["output"]["count"] >= 1, (operation, step)
                if operation == "delete":
                    assert step["output"]["count"] >= 1, (operation, step)

            grouped = table_workflow(
                "phase29-groups",
                {
                    "table_name": "node_crm",
                    "operation": "count",
                    "limit": 50,
                    "auto_create": True,
                },
                groups=[group_frame()],
            )
            publish(base, grouped)
            saved = call(base, "/api/workflows/phase29-groups")
            assert saved["workflow"]["groups"] == [group_frame()], saved
            disclosure = {**group_frame(title="Storage & Alerts"),
                          "description": "Review <alerts> before shipping.", "collapsed": True}
            updated = table_workflow(
                "phase29-groups",
                {
                    "table_name": "node_crm",
                    "operation": "count",
                    "limit": 50,
                    "auto_create": True,
                },
                groups=[disclosure, group_frame("group-ai", "Web Ingestion")],
            )
            updated_revision = call(
                base,
                scoped("/api/workflows"),
                method="POST",
                status=201,
                payload={
                    "workflow": updated,
                    "expected_revision": saved["revision"],
                    "version_note": "Add canvas groups",
                },
            )
            loaded_groups = call(base, "/api/workflows/phase29-groups")["workflow"]["groups"]
            assert loaded_groups == updated["groups"], loaded_groups
            for invalid in ("x" * 281, "first line\nnext line"):
                malformed = {**updated, "groups": [{**disclosure, "description": invalid}]}
                rejected = publish(base, malformed, expected_revision=updated_revision["revision"], status=400)
                assert rejected["message"] == "invalid canvas group description", rejected
            versions = call(base, "/api/workflows/phase29-groups/versions")
            assert len(versions) >= 2, versions
            diff = call(
                base,
                f"/api/workflows/phase29-groups/versions/{versions[-1]['version']}/diff?compare_to=current",
            )
            encoded_diff = json.dumps(diff)
            assert "group-ai" in encoded_diff or diff.get("added_groups") or diff.get("modified_groups"), diff
            assert disclosure in diff["modified_groups"], diff
            restored = call(
                base,
                f"/api/workflows/phase29-groups/versions/{versions[-1]['version']}/restore",
                method="POST",
            )
            assert restored["revision"]["workflow"]["groups"] == [group_frame()], restored

            bundle = call(base, f"/api/workspaces/{WORKSPACE}/bundle")
            exported = next(item for item in bundle["workflows"] if item["id"] == "phase29-groups")
            assert exported["groups"], exported
            imported = call(
                base,
                f"/api/workspaces/{IMPORT_WORKSPACE}/bundle/import",
                method="POST",
                payload={"bundle": bundle, "mode": "overwrite", "dry_run": False},
            )
            assert imported["created"]["workflows"] >= 1 or imported.get("updated"), imported
            listed_imported = call(base, scoped("/api/workflows", IMPORT_WORKSPACE))
            loaded = None
            for item in listed_imported:
                candidate = call(base, f"/api/workflows/{item['id']}")
                if candidate["workflow"].get("groups"):
                    loaded = candidate
                    break
            assert loaded and loaded["workflow"].get("groups"), listed_imported

            schema25 = {
                "schema_version": 25,
                "id": "phase29-legacy-extract",
                "name": "Legacy extract",
                "permission_mode": "full_access",
                "nodes": [
                    {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
                    {
                        "id": "reader",
                        "kind": "web_extract",
                        "web_extract": {
                            "html_input": "<html><title>Hi</title><p>Hello</p></html>",
                            "mode": "markdown",
                        },
                    },
                ],
                "edges": [{"from": "start", "from_port": "main", "to": "reader", "to_port": "main"}],
            }
            publish(base, schema25)

            rejected = table_workflow(
                "phase29-old-schema",
                {"table_name": "node_crm", "operation": "count", "limit": 50},
                schema=25,
            )
            publish(base, rejected, status=400)

            preflight = call(
                base,
                "/api/workflows/preflight",
                method="POST",
                payload={
                    "workspace_id": WORKSPACE,
                    "graph": table_workflow(
                        "phase29-empty",
                        {"table_name": "", "operation": "insert", "record_template": {"title": "x"}, "limit": 50},
                    ),
                },
            )
            codes = {item["code"] for item in preflight["checks"]}
            assert "data_table_name_missing" in codes, preflight

            templates = call(base, "/api/workflow-templates")
            assert any(item["id"] == "web-research-data-table-crm" for item in templates)
            instantiated = call(
                base,
                scoped("/api/workflow-templates/web-research-data-table-crm/instantiate"),
                method="POST",
                status=201,
                payload={},
            )
            created_template = instantiated["workflow"]["workflow"]
            assert created_template["schema_version"] == 26, created_template
            assert len(created_template.get("groups") or []) == 2, created_template
            reader = next(node for node in created_template["nodes"] if node["id"] == "reader")
            router = next(node for node in created_template["nodes"] if node["id"] == "classify")
            assert reader["web_extract"]["url"] == "{{input.url}}" and not reader["web_extract"].get("html_input")
            assert not router.get("pin_enabled") and not router.get("pinned_output")
            # Phase 90's smoke verifies actual CRM rows from local pages and model replies.

            generated = call(
                base,
                "/api/workflows/generate",
                method="POST",
                payload={
                    "workspace_id": WORKSPACE,
                    "prompt": "Save CRM records into a data table",
                    "mode": "replace",
                },
            )
            assert any(node["kind"] == "data_table" for node in generated["workflow"]["nodes"]), generated
            generated_pt = call(
                base,
                "/api/workflows/generate",
                method="POST",
                payload={
                    "workspace_id": WORKSPACE,
                    "prompt": "Quero salvar registros numa tabela do banco de dados e planilha CRM",
                    "mode": "replace",
                },
            )
            assert any(node["kind"] == "data_table" for node in generated_pt["workflow"]["nodes"]), generated_pt

            call(base, f"/api/tables/{table_id}", method="DELETE")
            gone = call(base, scoped("/api/tables"))
            assert all(item["id"] != table_id for item in gone["tables"]), gone


if __name__ == "__main__":
    main()
