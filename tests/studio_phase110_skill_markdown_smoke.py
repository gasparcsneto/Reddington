"""Portable skill interchange, transactional import, and shared workflow/chat skill use."""
import json
import sqlite3
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase38_hermes_agent_smoke import agent_flow, call, run_agent, tool

BODY = "# Portable review\nKeep observations separate from conclusions.\n"
MARKDOWN = "---\nname: portable-review\ndescription: Review a report\n---\n" + BODY


class Model(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        req = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        prompt = next(m["content"] for m in req["messages"] if m["role"] == "user")
        if not isinstance(prompt, str):
            prompt = json.dumps(prompt)
        if "## Tool results so far" not in prompt:
            reply = tool("skill_read", id="portable-review")
        else:
            assert "Keep observations separate from conclusions." in prompt, prompt
            reply = "portable skill read"
        body = json.dumps({"choices": [{"message": {"role": "assistant", "content": reply}}]}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def main():
    mock = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    root = "/api/studio-skills"
    route = root + "/markdown/import"
    path = root + "/portable-review"
    try:
        with TemporaryDirectory() as tmp:
            database = Path(tmp) / "skills.sqlite"
            with launch(test_binary(), database) as base:
                preview = call(base, route, method="POST", payload={"markdown": MARKDOWN})
                assert not preview["committed"]
                assert preview["draft"]["prompt_template"] == BODY
                assert preview["draft"]["enabled"] is False
                assert preview["draft"]["allowed_tool_ids"] == []
                call(base, path, status=404)
                with sqlite3.connect(database) as db:
                    db.execute("CREATE TRIGGER refuse_import_history BEFORE INSERT ON studio_skill_versions "
                               "BEGIN SELECT RAISE(ABORT,'fixture'); END")
                call(base, route, method="POST", status=500, payload={"markdown": MARKDOWN, "commit": True})
                call(base, path, status=404)
                with sqlite3.connect(database) as db:
                    db.execute("DROP TRIGGER refuse_import_history")
                imported = call(base, route, method="POST", status=201,
                                payload={"markdown": MARKDOWN, "commit": True})["skill"]
                assert not imported["enabled"] and imported["prompt_template"] == BODY
                assert imported["allowed_tool_ids"] == [] and imported["preferred_model_class"] == "any"
                versions = call(base, path + "/versions")["versions"]
                assert len(versions) == 1 and versions[0]["snapshot"] == imported
                assert versions[0]["note"] == "imported SKILL.md"
                call(base, route, method="POST", status=409, payload={"markdown": MARKDOWN, "commit": True})
                call(base, route, method="POST", status=400,
                     payload={"markdown": MARKDOWN.replace("description:", "allowed-tools: shell_run\ndescription:")})
                key = "sk-" + "f6G2" * 8
                call(base, route, method="POST", status=400, payload={"markdown": MARKDOWN + key})
                exported = call(base, path + "/markdown")
                assert exported["filename"] == "SKILL.md"
                roundtrip = call(base, route, method="POST", payload={"markdown": exported["markdown"]})["draft"]
                assert roundtrip == preview["draft"], roundtrip
                edited = call(base, path + "/content", method="PUT", payload={
                    "name": "Reviewed skill", "description": imported["description"],
                    "prompt_template": BODY, "enabled": True})
                assert edited["enabled"] is False, edited
                assert call(base, path + "/versions")["versions"][0]["snapshot"] == edited
                enabled = call(base, path + "/enable", method="POST", payload={})
                assert enabled["enabled"]
                call(base, "/api/model-providers", method="POST", status=201, payload={
                    "id": "phase38-model", "name": "portable skill stand-in", "kind": "openai_compatible",
                    "classification": "standard", "locality": "local", "model_id": "scripted",
                    "base_url": f"http://127.0.0.1:{mock.server_address[1]}/v1", "enabled": True})
                output, invoked, _ = run_agent(base, "p110-skill", "skill", ["skill_read"])
                assert output["reply"] == "portable skill read", output
                assert len(invoked) == 1 and invoked[0]["tool_name"] == "skill_read"
                workflow = agent_flow("p110-chat", "skill", ["skill_read"])
                call(base, "/api/workflows", method="POST", status=201,
                     payload={"workflow": workflow, "expected_revision": None})
                chat = call(base, "/api/chat/sessions", method="POST", status=201,
                            payload={"mode": "workflow", "workflow_id": workflow["id"], "title": "Portable skill"})
                turn = call(base, f"/api/chat/sessions/{chat['id']}/messages", method="POST",
                            payload={"content": "Read the portable review skill"})
                assert "portable skill read" in turn["assistant"]["content"] and turn["assistant"]["run_id"], turn
            with launch(test_binary(), database) as base:
                assert call(base, path) == enabled
                assert len(call(base, path + "/versions")["versions"]) == 3
    finally:
        mock.shutdown()


if __name__ == "__main__":
    main()
