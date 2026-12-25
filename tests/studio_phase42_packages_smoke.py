"""Export a package from one Reddington instance and import it into another,
mapping its model provider and credential profile to what the second has."""

import json
import os
import sqlite3
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary

ENV = {
    "PHASE42_SRC_KEY": "phase42-source-model-key-value",
    "PHASE42_CRM_TOKEN": "phase42-source-crm-value",
    "PHASE42_TARGET_CRM": "phase42-target-crm-value",
    "PHASE42_CLOUD_KEY": "phase42-cloud-key-value",
}
SEEN = {"models": [], "crm": []}


class Handler(BaseHTTPRequestHandler):
    """An OpenAI-compatible model endpoint and a bearer-protected REST endpoint."""

    def log_message(self, format, *args):
        return

    def reply(self, payload, status=200):
        body = json.dumps(payload).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        if self.path == "/crm/leads":
            SEEN["crm"].append(self.headers.get("Authorization"))
            return self.reply({"leads": 3})
        self.reply({"error": "not found"}, 404)

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers.get("Content-Length", "0"))) or b"{}")
        model = str(request.get("model", ""))
        SEEN["models"].append(model)
        text = f"hello from {model}"
        if not request.get("stream"):
            return self.reply({"choices": [{"message": {"content": text}}]})
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        frame = json.dumps({"choices": [{"delta": {"content": text}}]})
        self.wfile.write(f"data: {frame}\n\ndata: [DONE]\n\n".encode())
        self.wfile.flush()


def call(base, path, *, method="GET", payload=None, status=200):
    body = None if payload is None else json.dumps(payload).encode()
    headers = {"Content-Type": "application/json"} if body is not None else {}
    try:
        response = urlopen(Request(base + path, body, headers, method=method), timeout=30)
    except HTTPError as error:
        response = error
    with response:
        data = response.read()
        assert response.status == status, (method, path, response.status, status, data[:400])
        return json.loads(data) if data else None


def provider(base, provider_id, model_id, base_url, locality="local", **extra):
    call(base, "/api/model-providers", method="POST", status=201, payload={
        "id": provider_id, "name": provider_id, "kind": "openai_compatible", "classification": "standard",
        "locality": locality, "model_id": model_id, "base_url": base_url, "enabled": True, **extra})


def credential(base, profile_id, env_name):
    call(base, "/api/credentials", method="POST", status=201, payload={
        "id": profile_id, "name": profile_id, "kind": "bearer_token", "env_var_name": env_name})


def publish(base, workflow):
    call(base, "/api/workflows", method="POST", status=201, payload={"expected_revision": None, "workflow": workflow})


def flow(workflow_id, nodes):
    ids = ["start"] + [node["id"] for node in nodes]
    return {"schema_version": 26, "id": workflow_id, "name": workflow_id, "permission_mode": "full_access",
            "nodes": [{"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}}, *nodes],
            "edges": [{"from": a, "from_port": "main", "to": b, "to_port": "main"} for a, b in zip(ids, ids[1:])]}


def main():
    binary = test_binary()
    mock = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    mock_base = f"http://127.0.0.1:{mock.server_address[1]}"
    os.environ.update(ENV)
    try:
        with TemporaryDirectory() as tmp:
            # ---- Source instance: build something worth sharing and pack it. ----
            with launch(binary, Path(tmp) / "source.sqlite") as base:
                provider(base, "src-gpt", "source-model", f"{mock_base}/v1", api_key_env="PHASE42_SRC_KEY")
                credential(base, "crm", "PHASE42_CRM_TOKEN")
                call(base, "/api/variables", method="POST", status=201,
                     payload={"id": "team", "key": "TEAM_NAME", "value": "Growth", "description": "Team in greetings"})
                call(base, "/api/tables", method="POST", status=201, payload={
                    "name": "leads", "description": "Captured leads",
                    "columns": [{"name": "email", "type": "string"}, {"name": "score", "type": "number"}]})
                call(base, "/api/studio-skills", method="POST", status=201, payload={
                    "id": "brief", "name": "Brief writer", "description": "Write a short brief.",
                    "prompt_template": "Write a concise brief from the workflow input.", "tags": ["pack"],
                    "preferred_model_class": "standard", "allowed_tool_ids": [], "enabled": True})
                call(base, "/api/prompts", method="POST", status=201, payload={
                    "id": "pack-prompt", "name": "Pack prompt", "description": "Greets a lead",
                    "system_prompt": "Be brief.", "user_template": "Greet {{name}}", "variables": ["name"],
                    "tags": ["pack"], "recommended_profile": "standard"})
                publish(base, flow("pkg-child", [{"id": "note", "kind": "transform", "transform": {
                    "operation": "template", "output_field": "note", "template": "child saw {{input.topic}}"}}]))
                publish(base, flow("pkg-main", [
                    {"id": "ask", "kind": "llm", "model": {"provider_id": "src-gpt", "prompt": "Greet the {{vars.TEAM_NAME}} team."}},
                    {"id": "fetch", "kind": "http", "http": {"method": "GET", "url": f"{mock_base}/crm/leads",
                                                             "credential_profile_id": "crm", "timeout_ms": 10000,
                                                             "allow_private_hosts": True}},
                    {"id": "child", "kind": "subworkflow", "subworkflow": {"workflow_id": "pkg-child", "max_depth": 2}},
                ]))
                call(base, "/api/packages/export", method="POST", status=400, payload={"id": "empty", "name": "Empty"})
                call(base, "/api/packages/export", method="POST", status=400,
                     payload={"id": "ghost", "name": "Ghost", "workflow_ids": ["missing-flow"]})
                package = call(base, "/api/packages/export", method="POST", payload={
                    "id": "lead-kit", "name": "Lead kit", "version": "1.2.0", "description": "Greets and enriches leads",
                    "author": "Growth team", "workflow_ids": ["pkg-main"], "prompt_ids": ["pack-prompt"],
                    "skill_ids": ["brief"], "table_names": ["leads"]})
            contents, needs = package["contents"], package["requirements"]
            assert package["format"] == "reddington.package" and package["version"] == "1.2.0", package.keys()
            assert sorted(w["id"] for w in contents["workflows"]) == ["pkg-child", "pkg-main"], "sub-workflow not packed"
            assert [v["key"] for v in contents["variables"]] == ["TEAM_NAME"], contents["variables"]
            assert [t["name"] for t in contents["data_tables"]] == ["leads"] and len(contents["data_tables"][0]["columns"]) == 2
            assert [s["id"] for s in contents["skills"]] == ["brief"] and [p["id"] for p in contents["prompt_templates"]] == ["pack-prompt"]
            need = needs["providers"][0]
            assert (need["id"], need["model_tier"], need["location"], need["api_key_env"]) == (
                "src-gpt", "standard", "local", "PHASE42_SRC_KEY"), need
            assert needs["credentials"][0]["env_var_name"] == "PHASE42_CRM_TOKEN", needs
            template = package["env_template"]
            assert "PHASE42_SRC_KEY=\n" in template and "PHASE42_CRM_TOKEN=\n" in template, template
            text = json.dumps(package)
            assert not [value for value in ENV.values() if value in text], "a secret value was packed"
            assert len(package["integrity"]["sha256"]) == 64

            # ---- Target instance: different provider and credential ids. ----
            database = Path(tmp) / "target.sqlite"
            with launch(binary, database) as base:
                provider(base, "local-llama", "target-model", f"{mock_base}/v1")
                provider(base, "cloud-x", "cloud-model", "https://api.example.com/v1", locality="cloud",
                         api_key_env="PHASE42_CLOUD_KEY")
                credential(base, "my-crm", "PHASE42_TARGET_CRM")

                report = call(base, "/api/packages/inspect", method="POST", payload={"package": package})
                assert report["package"]["id"] == "lead-kit" and report["ready"] is False, report
                assert report["contents"]["workflows"] == [{"id": "pkg-child", "name": "pkg-child"},
                                                           {"id": "pkg-main", "name": "pkg-main"}], report["contents"]
                wanted = report["requirements"]["providers"][0]
                # Candidates keep the model tier and the location: the cloud provider is not offered.
                assert wanted["status"] == "needs_mapping" and "local-llama" in wanted["candidates"], wanted
                assert "cloud-x" not in wanted["candidates"] and "cloud-x" in wanted["all_local"], wanted
                assert wanted["suggested"] in wanted["candidates"], wanted
                profile = report["requirements"]["credentials"][0]
                assert (profile["status"], profile["suggested"]) == ("needs_mapping", "my-crm"), profile
                env = {item["name"]: item["present"] for item in report["requirements"]["env"]}
                assert env == {"PHASE42_SRC_KEY": True, "PHASE42_CRM_TOKEN": True}, env
                assert report["conflicts"] == {"workflows": [], "data_tables": []} and report["installed"] is None

                # A changed file, a secret inside, or a bad mapping are refused.
                tampered = json.loads(json.dumps(package))
                tampered["contents"]["workflows"][0]["name"] = "patched"
                refused = call(base, "/api/packages/inspect", method="POST", status=400, payload={"package": tampered})
                assert "integrity" in refused["message"], refused
                call(base, "/api/packages/import", method="POST", status=400, payload={"package": tampered})
                call(base, "/api/packages/inspect", method="POST", status=400, payload={"package": {"format": "x"}})
                maps = {"provider_map": {"src-gpt": "local-llama"}, "credential_map": {"crm": "my-crm"}}
                call(base, "/api/packages/import", method="POST", status=400,
                     payload={"package": package, "provider_map": {"src-gpt": "no-such-provider"}})
                call(base, "/api/packages/import", method="POST", status=400,
                     payload={"package": package, "provider_map": {"not-in-package": "local-llama"}})

                # Dry run: reports what would happen and changes nothing.
                preview = call(base, "/api/packages/import", method="POST", payload={"package": package, "dry_run": True})
                assert preview["dry_run"] is True and preview["created"]["workflows"] == 2, preview
                assert len(preview["blocking"]) == 1 and "src-gpt" in preview["blocking"][0], preview
                assert len([w for w in preview["warnings"] if "not mapped" in w]) == 1, preview["warnings"]
                unmapped = call(base, "/api/packages/import", method="POST", status=400, payload={"package": package})
                assert "src-gpt" in unmapped["message"] and "map it" in unmapped["message"], unmapped
                call(base, "/api/workflows/pkg-main", status=404)
                assert call(base, "/api/packages")["packages"] == []

                done = call(base, "/api/packages/import", method="POST", payload={"package": package, **maps})
                assert done["created"]["workflows"] == 2 and done["created"]["data_tables"] == 1, done
                assert done["created"]["skills"] == 1 and done["created"]["prompt_templates"] == 1, done
                assert done["created"]["variables"] == 1 and not done["blocking"] and not [w for w in done["warnings"] if "not mapped" in w], done
                imported = json.dumps(call(base, "/api/workflows/pkg-main"))
                assert '"provider_id": "local-llama"' in imported and "src-gpt" not in imported, imported[:400]
                assert '"credential_profile_id": "my-crm"' in imported, imported[:400]
                table = next(t for t in call(base, "/api/tables")["tables"] if t["name"] == "leads")
                assert [c["name"] for c in table["columns"]] == ["email", "score"] and table["row_count"] == 0, table

                # The imported workflow runs here with the mapped provider and credential.
                run_id = call(base, "/api/runs", method="POST", status=202,
                              payload={"workflow_id": "pkg-main", "input": {"topic": "pricing"}})["run_id"]
                deadline = time.time() + 40
                while time.time() < deadline:
                    run = call(base, f"/api/runs/{run_id}")
                    if run["state"] in {"succeeded", "dead_letter", "cancelled"}:
                        break
                    time.sleep(0.05)
                assert run["state"] == "succeeded", run
                assert "target-model" in SEEN["models"] and "source-model" not in SEEN["models"], SEEN["models"]
                assert SEEN["crm"] == [f"Bearer {ENV['PHASE42_TARGET_CRM']}"], "the mapped credential was not used"
                assert "child saw pricing" in json.dumps(run), "the packed sub-workflow did not run"
                assert not [value for value in ENV.values() if value in json.dumps(run)], "a secret reached the run"

                listed = call(base, "/api/packages")["packages"]
                assert [(p["id"], p["version"], p["installed_by"]) for p in listed] == [("lead-kit", "1.2.0", "local-operator")], listed
                assert call(base, "/api/packages/lead-kit")["sha256"] == package["integrity"]["sha256"]
                again = call(base, "/api/packages/inspect", method="POST", payload={"package": package})
                assert again["conflicts"] == {"workflows": ["pkg-child", "pkg-main"], "data_tables": ["leads"]}, again["conflicts"]
                assert again["installed"]["version"] == "1.2.0"
                repeat = call(base, "/api/packages/import", method="POST", payload={"package": package, **maps})
                assert repeat["skipped"]["workflows"] == 2 and repeat["skipped"]["data_tables"] == 1, repeat
                assert "workflows" not in repeat["created"], repeat
                # Forgetting the package keeps what it imported.
                call(base, "/api/packages/lead-kit", method="DELETE", status=204)
                call(base, "/api/packages/lead-kit", status=404)
                call(base, "/api/workflows/pkg-main")
            blob = b"".join(path.read_bytes() for path in Path(tmp).glob("*.sqlite*"))
            for value in ENV.values():
                assert value.encode() not in blob, "a secret value was written to SQLite"
            with sqlite3.connect(database) as connection:
                version = connection.execute("PRAGMA user_version").fetchone()[0]
                assert version == 58, version
    finally:
        mock.shutdown()
    print(json.dumps({"studio_phase42_packages": "passed"}))


if __name__ == "__main__":
    sys.exit(main())
