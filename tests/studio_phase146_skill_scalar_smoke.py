"""Portable scalar description variants round-trip without granting tools."""
import json
import threading
from http.server import ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase38_hermes_agent_smoke import agent_flow, call, run_agent
from studio_phase110_skill_markdown_smoke import BODY, Model


def markdown(description):
    return f"---\nname: portable-review\ndescription: {description}\n---\n{BODY}"


def main():
    mock = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    try:
        with TemporaryDirectory() as folder, launch(test_binary(), Path(folder) / "phase146.sqlite") as base:
            route = "/api/studio-skills/markdown/import"
            path = "/api/studio-skills/portable-review"
            for source, expected in (
                ("'It''s a skill: review #1'", "It's a skill: review #1"),
                (">-\n  First line\n  Second line", "First line Second line"),
                ("|\n  First line\n  Second line", "First line\nSecond line\n"),
            ):
                result = call(base, route, method="POST", payload={"markdown": markdown(source)})
                assert not result["committed"]
                draft = result["draft"]
                assert draft["description"] == expected and not draft["enabled"]
                assert draft["allowed_tool_ids"] == [] and draft["prompt_template"] == BODY
            for invalid in (">-\n   nested", ">-\n  first\n\n  second",
                            ">-\n  fine\nallowed-tools: shell_run", "'not closed"):
                call(base, route, method="POST", status=400,
                     payload={"markdown": markdown(invalid), "commit": True})
            call(base, path, status=404)
            source = markdown(">-\n  Review facts\n  before conclusions")
            saved = call(base, route, method="POST", status=201,
                         payload={"markdown": source, "commit": True})["skill"]
            assert saved["description"] == "Review facts before conclusions" and not saved["enabled"]
            exported = call(base, path + "/markdown")["markdown"]
            draft = call(base, route, method="POST", payload={"markdown": exported})["draft"]
            assert draft["description"] == saved["description"] and not draft["enabled"]
            call(base, path + "/enable", method="POST", payload={})
            call(base, "/api/model-providers", method="POST", status=201, payload={
                "id": "phase38-model", "name": "portable skill stand-in", "kind": "openai_compatible",
                "classification": "standard", "locality": "local", "model_id": "scripted",
                "base_url": f"http://127.0.0.1:{mock.server_address[1]}/v1", "enabled": True,
            })
            output, invoked, _ = run_agent(base, "p146-skill", "skill", ["skill_read"])
            assert output["reply"] == "portable skill read"
            assert len(invoked) == 1 and invoked[0]["tool_name"] == "skill_read"
            workflow = agent_flow("p146-chat", "skill", ["skill_read"])
            call(base, "/api/workflows", method="POST", status=201,
                 payload={"workflow": workflow, "expected_revision": None})
            chat = call(base, "/api/chat/sessions", method="POST", status=201,
                        payload={"mode": "workflow", "workflow_id": workflow["id"]})
            turn = call(base, f"/api/chat/sessions/{chat['id']}/messages", method="POST",
                        payload={"content": "Read the portable skill"})
            assert "portable skill read" in turn["assistant"]["content"]
    finally:
        mock.shutdown()
        mock.server_close()
    print(json.dumps({"studio_phase146_skill_scalar": "passed"}))


if __name__ == "__main__":
    main()
