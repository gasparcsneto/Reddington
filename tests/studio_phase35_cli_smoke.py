"""Exercise the headless `reddington run --workflow` command against a Studio database."""

import base64
import json
import os
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "tests" / "fixtures" / "workflow-headless-pipeline.json"
WORKSPACE = "phase35-lab"
EMAIL = "jane@example.com"


def scoped(path):
    join = "&" if "?" in path else "?"
    return f"{path}{join}workspace_id={WORKSPACE}"


def call(base, path, *, method="GET", payload=None, status=200):
    body = None if payload is None else json.dumps(payload).encode()
    headers = {"Content-Type": "application/json"} if body is not None else {}
    try:
        response = urlopen(Request(base + path, body, headers, method=method), timeout=30)
    except HTTPError as error:
        response = error
    with response:
        raw = response.read()
        assert response.status == status, (path, response.status, status, raw)
        return json.loads(raw) if raw else None


def cli(binary, db, *arguments, code=0):
    environment = {**os.environ, "REDDINGTON_DB": str(db)}
    done = subprocess.run(
        [str(binary), "run", *arguments],
        capture_output=True,
        text=True,
        timeout=60,
        env=environment,
    )
    assert done.returncode == code, (arguments, done.returncode, done.stdout, done.stderr)
    return done


def steps(view):
    return {step["node_id"]: step for step in view["steps"]}


def media_workflow(file_id=None):
    media = {"mode": "extract_text", "max_chars": 1200}
    if file_id:
        media["file_id"] = file_id
    return {
        "schema_version": 26,
        "id": "phase35-media",
        "name": "Phase 35 headless media",
        "permission_mode": "full_access",
        "nodes": [
            {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
            {"id": "media", "kind": "media", "media": media},
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "media", "to_port": "main"}],
    }


def human_workflow():
    return {
        "schema_version": 26,
        "id": "phase35-human",
        "name": "Phase 35 headless human input",
        "permission_mode": "full_access",
        "nodes": [
            {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
            {
                "id": "ask",
                "kind": "human_input",
                "human_input": {
                    "title": "Approve the headless run?",
                    "instructions": "Answer in the Studio Approvals Inbox.",
                    "fields": [{"key": "approved", "label": "Approved"}],
                },
            },
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "ask", "to_port": "main"}],
    }


def main():
    binary = test_binary()
    with TemporaryDirectory() as tmp:
        tmp = Path(tmp)
        db = tmp / "phase35.sqlite"

        # The Studio prepares the workspace and a vault file; the CLI reuses that database.
        with launch(binary, db) as base:
            call(base, "/api/workspaces", method="POST", status=201,
                 payload={"id": WORKSPACE, "name": "Phase 35 lab"})
            uploaded = call(base, scoped("/api/files/upload"), method="POST", payload={
                "workspace_id": WORKSPACE,
                "filename": "notes.txt",
                "mime_type": "text/plain",
                "content_base64": base64.b64encode(b"Phase 35 headless document").decode(),
            })
            file_id = uploaded["file"]["id"] if "file" in uploaded else uploaded["id"]

        # Six recent node kinds in one headless pipeline.
        done = cli(binary, db, "--workflow", str(FIXTURE), "--workspace", WORKSPACE, "--input",
                   json.dumps({"query": "alpha", "reply": f"mail me at {EMAIL}", "text": f"mail me at {EMAIL}"}))
        view = json.loads(done.stdout)
        assert view["state"] == "succeeded" and view["revision"] == 1, view
        by_node = steps(view)
        assert set(by_node) == {"start", "filter", "reader", "store", "crm", "alert"}, by_node
        assert all(step["state"] == "succeeded" for step in by_node.values()), by_node
        assert by_node["filter"]["output"]["redactions"] == ["email"], by_node["filter"]
        assert EMAIL not in json.dumps(by_node["filter"]["output"]), by_node["filter"]
        assert "Hello headless" in by_node["reader"]["output"]["markdown"], by_node["reader"]
        assert by_node["store"]["output"]["cache_key"] == "alpha", by_node["store"]
        assert by_node["crm"]["output"]["count"] == 1, by_node["crm"]
        assert by_node["alert"]["output"]["channel"] == "in_app", by_node["alert"]

        # An unchanged file reuses the revision; a stored id runs without the file.
        again = json.loads(cli(binary, db, "--workflow", str(FIXTURE),
                               "--input", '{"query":"beta","reply":"second"}').stdout)
        assert again["revision"] == 1 and again["id"] != view["id"], again
        by_id = json.loads(cli(binary, db, "--workflow=phase35-headless", "--revision=1",
                               "--input-file", str(write(tmp / "in.json", {"query": "gamma", "reply": "third"}))).stdout)
        assert by_id["state"] == "succeeded" and by_id["input"]["query"] == "gamma", by_id

        # An edited file publishes the next revision.
        edited = json.loads(FIXTURE.read_text())["workflow"]
        edited["name"] = "Phase 35 headless pipeline v2"
        bumped = json.loads(cli(binary, db, "--workflow", str(write(tmp / "edited.json", edited)),
                                "--input", '{"query":"delta","reply":"fourth"}').stdout)
        assert bumped["revision"] == 2, bumped

        # Media reads the vault file uploaded through the Studio.
        media = json.loads(cli(binary, db, "--workflow", str(write(tmp / "media.json", media_workflow(file_id))),
                               "--workspace", WORKSPACE).stdout)
        assert media["state"] == "succeeded", media
        assert "Phase 35 headless document" in json.dumps(steps(media)["media"]["output"]), media

        # --attach puts a local file in the vault and hands it to the run, with no Studio upload.
        local = tmp / "brief.txt"
        local.write_text("Attached straight from the terminal")
        loose = media_workflow()
        loose["id"] = "phase35-media-attach"
        attached = json.loads(cli(binary, db, "--workflow", str(write(tmp / "attach.json", loose)),
                                  "--workspace", WORKSPACE, "--attach", str(local),
                                  "--input", '{"attachments": []}').stdout)
        assert attached["state"] == "succeeded", attached
        listed = attached["input"]["attachments"]
        assert len(listed) == 1 and listed[0]["filename"] == "brief.txt" and listed[0]["file_id"], listed
        assert "Attached straight from the terminal" in json.dumps(steps(attached)["media"]["output"]), attached
        for bad in (["--attach", str(tmp / "no-such-file.txt")], ["--attach", str(local), "--input", '{"attachments": "x"}']):
            refused = cli(binary, db, "--workflow", "phase35-media-attach", *bad, code=64)
            assert refused.stdout == "" and "attach" in refused.stderr, refused
        # Run by id: the file lands in the vault of the workflow's own workspace.
        by_id = json.loads(cli(binary, db, "--workflow", "phase35-media-attach", "--attach", str(local)).stdout)
        assert by_id["state"] == "succeeded", by_id
        with launch(binary, db) as base:
            names = [item["filename"] for item in call(base, scoped("/api/files"))]
            assert names.count("brief.txt") == 2, names
            assert "brief.txt" not in json.dumps(call(base, "/api/files")), "an attachment leaked into the default workspace"

        # Failure, pause, timeout and usage map to distinct exit codes.
        broken = media_workflow()
        broken["id"] = "phase35-media-missing"
        failed = json.loads(cli(binary, db, "--workflow", str(write(tmp / "broken.json", broken)), code=1).stdout)
        assert failed["state"] == "dead_letter", failed
        waiting = cli(binary, db, "--workflow", str(write(tmp / "human.json", human_workflow())), code=3)
        assert json.loads(waiting.stdout)["state"] == "waiting_human", waiting.stdout
        assert "waiting for human input" in waiting.stderr, waiting.stderr
        for bad in (["--workflow", "missing-workflow"], [], ["--workflow", str(FIXTURE), "--input", "[1]"],
                    ["--workflow", str(FIXTURE), "--api-key", "sk-phase35-secret"],
                    ["--workflow", str(ROOT / "tests" / "fixtures" / "workflow-mcp-v2.json")]):
            rejected = cli(binary, db, *bad, code=64)
            assert rejected.stdout == "" and rejected.stderr.startswith("reddington run: "), rejected
            assert "sk-phase35-secret" not in rejected.stderr, rejected

        # The Studio sees everything the CLI produced.
        with launch(binary, db) as base:
            listed = call(base, scoped("/api/workflows"))
            assert {"phase35-headless", "phase35-media"} <= {item["id"] for item in listed}, listed
            runs = call(base, "/api/workflows/phase35-headless/runs")
            assert len(runs) == 4, runs
            assert call(base, f"/api/runs/{view['id']}")["state"] == "succeeded"
            feed = call(base, scoped("/api/notifications"))
            assert any("alpha" in item["message"] for item in feed["notifications"]), feed
            cached = call(base, scoped("/api/cache?namespace=phase35"))
            assert "alpha" in json.dumps(cached), cached
            pending = call(base, "/api/human-tasks?status=pending")
            assert "Approve the headless run?" in json.dumps(pending), pending
            stored = steps(call(base, f"/api/runs/{view['id']}"))
            assert EMAIL not in json.dumps(stored["filter"]["output"]), stored["filter"]


def write(path, payload):
    path.write_text(json.dumps(payload))
    return path


if __name__ == "__main__":
    main()
