"""Exercise schema-19 sandboxed code nodes, sticky notes, generate, and preflight."""

import json
import os
import time
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary

WORKSPACE = "phase21-lab"
IMPORT_WORKSPACE = "phase21-import"
SECRET = "sk-phase21-secret-token"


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


def assert_secret_hygiene(payload):
    encoded = payload if isinstance(payload, str) else json.dumps(payload)
    assert "sk-" not in encoded, encoded
    assert SECRET not in encoded, encoded
    assert "api_key=" not in encoded.lower(), encoded
    assert "Bearer " not in encoded, encoded
    assert '"api_key"' not in encoded, encoded


def wait_run(base, run_id, wanted, timeout=12):
    deadline = time.time() + timeout
    run = None
    while time.time() < deadline:
        run = call(base, f"/api/runs/{run_id}")
        if run["state"] in wanted:
            return run
        time.sleep(0.05)
    raise AssertionError(run)


def sticky(note_id="note-pipeline", title="Code transform"):
    return {
        "id": note_id,
        "kind": "sticky",
        "title": title,
        "body": "Sandboxed Python reshapes upstream JSON.",
        "color": "amber",
        "x": 40,
        "y": 260,
        "width": 220,
        "height": 140,
    }


def code_workflow(workflow_id, script, permission_mode="full_access", pin=False, annotations=None):
    node = {
        "id": "shape",
        "kind": "code",
        "code": {
            "language": "python",
            "timeout_ms": 2000,
            "script": script,
        },
    }
    if pin:
        node["pin_enabled"] = True
        node["pinned_output"] = {"kind": "code", "result": {"pinned": True}, "pinned": True}
    return {
        "schema_version": 19,
        "id": workflow_id,
        "name": "Phase 21 code",
        "permission_mode": permission_mode,
        "annotations": annotations if annotations is not None else [sticky()],
        "nodes": [
            {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
            node,
            {"id": "done", "kind": "set", "fields": {"status": "ok"}},
        ],
        "edges": [
            {"from": "start", "from_port": "main", "to": "shape", "to_port": "main"},
            {"from": "shape", "from_port": "main", "to": "done", "to_port": "main"},
        ],
    }


SAFE_SCRIPT = (
    "payload = dict(input)\n"
    "result = {\n"
    "    'prompt': payload.get('prompt', ''),\n"
    "    'chars': len(str(payload.get('prompt', ''))),\n"
    "    'label': vars.get('PIPELINE', 'code-transform'),\n"
    "}\n"
)


def main():
    binary = test_binary()
    assert binary.exists(), f"missing test binary {binary}"
    with TemporaryDirectory() as tmp:
        db = Path(tmp) / "phase21.sqlite"
        with launch(binary, db) as base:
            call(
                base,
                "/api/workspaces",
                method="POST",
                status=201,
                payload={"id": WORKSPACE, "name": "Phase 21 Lab"},
            )
            call(
                base,
                "/api/workspaces",
                method="POST",
                status=201,
                payload={"id": IMPORT_WORKSPACE, "name": "Phase 21 Import"},
            )
            call(
                base,
                "/api/variables",
                method="POST",
                status=201,
                payload={
                    "id": "phase21-pipeline",
                    "workspace_id": WORKSPACE,
                    "key": "PIPELINE",
                    "value": "studio",
                },
            )

            tested = call(
                base,
                "/api/nodes/code/test",
                method="POST",
                payload={
                    "workspace_id": WORKSPACE,
                    "script": SAFE_SCRIPT,
                    "input": {"prompt": "hello studio"},
                    "timeout_ms": 2000,
                },
            )
            assert tested["ok"] is True, tested
            assert tested["result"]["prompt"] == "hello studio", tested
            assert tested["result"]["chars"] == 12, tested
            assert tested["result"]["label"] == "studio", tested
            assert tested["duration_ms"] >= 0, tested
            assert_secret_hygiene(tested)

            for blocked in (
                "import os\nresult = 1\n",
                "result = open('secret.txt').read()\n",
                "result = eval('1+1')\n",
                "result = ().__class__.__subclasses__()\n",
            ):
                rejected = call(
                    base,
                    "/api/nodes/code/test",
                    method="POST",
                    payload={
                        "workspace_id": WORKSPACE,
                        "script": blocked,
                        "input": {"prompt": "nope"},
                    },
                )
                assert rejected["ok"] is False, rejected
                assert rejected.get("error"), rejected
                assert rejected.get("error_kind") in {"ast", "syntax"}, rejected
                assert_secret_hygiene(rejected)

            call(
                base,
                scoped("/api/workflows"),
                method="POST",
                status=201,
                payload={
                    "workflow": code_workflow("phase21-code", SAFE_SCRIPT),
                    "expected_revision": None,
                    "version_note": "Add code node and sticky note",
                },
            )
            queued = call(
                base,
                "/api/runs",
                method="POST",
                status=202,
                payload={"workflow_id": "phase21-code", "input": {"prompt": "hello studio"}},
            )
            finished = wait_run(base, queued["run_id"], {"succeeded", "dead_letter", "cancelled"})
            assert finished["state"] == "succeeded", finished
            shape = next(step for step in finished["steps"] if step["node_id"] == "shape")
            assert shape["output"]["kind"] == "code", shape
            assert shape["output"]["result"]["prompt"] == "hello studio", shape
            assert shape["output"]["result"]["label"] == "studio", shape
            done = next(step for step in finished["steps"] if step["node_id"] == "done")
            assert done["output"]["result"]["chars"] == 12, done
            timeline = call(base, f"/api/runs/{queued['run_id']}/timeline")
            kinds = [step["node_kind"] for step in timeline["steps"]]
            assert "code" in kinds, timeline
            assert_secret_hygiene(timeline)

            planned = code_workflow("phase21-plan", SAFE_SCRIPT)
            planned["nodes"][1]["permission_mode"] = "plan"
            call(
                base,
                scoped("/api/workflows"),
                method="POST",
                status=201,
                payload={"workflow": planned, "expected_revision": None},
            )
            plan_run = call(
                base,
                "/api/runs",
                method="POST",
                status=202,
                payload={"workflow_id": "phase21-plan", "input": {"prompt": "preview"}},
            )
            plan_view = wait_run(base, plan_run["run_id"], {"succeeded", "dead_letter", "cancelled"})
            plan_step = next(step for step in plan_view["steps"] if step["node_id"] == "shape")
            assert plan_step["output"]["planned"] is True, plan_step
            assert plan_step["output"]["ast_ok"] is True, plan_step

            call(
                base,
                scoped("/api/workflows"),
                method="POST",
                status=201,
                payload={
                    "workflow": code_workflow("phase21-pin", SAFE_SCRIPT, pin=True),
                    "expected_revision": None,
                },
            )
            pinned = call(
                base,
                "/api/runs",
                method="POST",
                status=202,
                payload={"workflow_id": "phase21-pin", "input": {"prompt": "pinned"}},
            )
            pin_view = wait_run(base, pinned["run_id"], {"succeeded", "dead_letter", "cancelled"})
            pin_step = next(step for step in pin_view["steps"] if step["node_id"] == "shape")
            assert pin_step["output"]["pinned"] is True, pin_step

            unsafe = code_workflow("phase21-unsafe", "import os\nresult = os.listdir('.')\n")
            call(
                base,
                scoped("/api/workflows"),
                method="POST",
                status=201,
                payload={"workflow": unsafe, "expected_revision": None},
            )
            unsafe_run = call(
                base,
                "/api/runs",
                method="POST",
                status=202,
                payload={"workflow_id": "phase21-unsafe", "input": {"prompt": "blocked"}},
            )
            unsafe_view = wait_run(
                base, unsafe_run["run_id"], {"succeeded", "dead_letter", "cancelled"}
            )
            assert unsafe_view["state"] == "dead_letter", unsafe_view

            preflight_fail = call(
                base,
                "/api/workflows/preflight",
                method="POST",
                payload={"workspace_id": WORKSPACE, "graph": unsafe},
            )
            assert preflight_fail["ok"] is False, preflight_fail
            codes = {check["code"] for check in preflight_fail["checks"]}
            assert "unsafe_code_script" in codes, preflight_fail

            preflight_ok = call(
                base,
                "/api/workflows/preflight",
                method="POST",
                payload={
                    "workspace_id": WORKSPACE,
                    "graph": code_workflow("phase21-code", SAFE_SCRIPT),
                },
            )
            assert preflight_ok["ok"] is True, preflight_ok

            portuguese = call(
                base,
                "/api/workflows/generate",
                method="POST",
                payload={
                    "workspace_id": WORKSPACE,
                    "prompt": "Usar um script python para calcular e fazer parser do código",
                    "mode": "replace",
                },
            )
            assert portuguese["source"] == "planner", portuguese
            graph = portuguese["workflow"]
            assert graph["schema_version"] == 19, graph
            assert any(node["kind"] == "code" for node in graph["nodes"]), graph
            assert_secret_hygiene(portuguese)

            english = call(
                base,
                "/api/workflows/generate",
                method="POST",
                payload={
                    "workspace_id": WORKSPACE,
                    "prompt": "Run a python script parser to calculate totals",
                    "mode": "replace",
                },
            )
            english_graph = english["workflow"]
            assert english_graph["schema_version"] == 19, english_graph
            assert any(node["kind"] == "code" for node in english_graph["nodes"]), english_graph

            templates = call(base, "/api/workflow-templates")
            assert any(item["id"] == "data-pipeline-code-transform-router" for item in templates)
            instantiated = call(
                base,
                scoped("/api/workflow-templates/data-pipeline-code-transform-router/instantiate"),
                method="POST",
                status=201,
                payload={},
            )
            created = instantiated["workflow"]["workflow"]
            assert created["schema_version"] == 19, created
            assert any(node["kind"] == "code" for node in created["nodes"]), created
            assert created.get("annotations"), created
            router = next(node for node in created["nodes"] if node["kind"] == "router")
            assert len(router["router"]["provider_chain"]) == len(set(router["router"]["provider_chain"]))

            saved = call(base, "/api/workflows/phase21-code")
            assert saved["workflow"]["annotations"][0]["id"] == "note-pipeline", saved
            updated = code_workflow(
                "phase21-code",
                SAFE_SCRIPT,
                annotations=[sticky(title="Updated note"), sticky("note-review", "Review")],
            )
            call(
                base,
                scoped("/api/workflows"),
                method="POST",
                status=201,
                payload={
                    "workflow": updated,
                    "expected_revision": saved["revision"],
                    "version_note": "Edit sticky notes",
                },
            )
            versions = call(base, "/api/workflows/phase21-code/versions")
            assert len(versions) >= 2, versions
            diff = call(
                base,
                f"/api/workflows/phase21-code/versions/{versions[-1]['version']}/diff?compare_to=current",
            )
            encoded_diff = json.dumps(diff)
            assert "note-review" in encoded_diff or diff.get("added_annotations"), diff
            restored = call(
                base,
                f"/api/workflows/phase21-code/versions/{versions[-1]['version']}/restore",
                method="POST",
            )
            assert restored["revision"]["workflow"]["annotations"], restored

            bundle = call(base, f"/api/workspaces/{WORKSPACE}/bundle")
            exported = next(item for item in bundle["workflows"] if item["id"] == "phase21-code")
            assert exported["annotations"], exported
            imported = call(
                base,
                f"/api/workspaces/{IMPORT_WORKSPACE}/bundle/import",
                method="POST",
                payload={"bundle": bundle, "mode": "overwrite", "dry_run": False},
            )
            assert imported["created"]["workflows"] >= 1 or imported.get("updated"), imported
            listed = call(base, scoped("/api/workflows", IMPORT_WORKSPACE))
            match = next(
                (
                    item
                    for item in listed
                    if "phase21-code" in item["id"] or item.get("name") == "Phase 21 code"
                ),
                None,
            )
            assert match, listed
            loaded = call(base, f"/api/workflows/{match['id']}")
            assert loaded["workflow"].get("annotations"), loaded
            assert_secret_hygiene(bundle)


if __name__ == "__main__":
    main()
