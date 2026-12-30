"""Qualify named toolsets as copies into existing Agent permissions."""
import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
from unittest.mock import patch

from server_harness import launch, test_binary
from studio_phase41_access_roles_smoke import call as authorized, new_member
from studio_phase52_run_ceilings_smoke import call, run_to_end, save
from studio_phase183_thread_title_smoke import provider
from studio_phase198_agent_tool_presets_smoke import FLOW, PROFILE, PROVIDER, chat, model_fixture, workflow


REGISTRY = "/api/agent-toolsets"


def endpoints(base):
    call(base, "/api/workspaces", method="POST", status=201,
         payload={"id": "team", "name": "Team"})
    draft = {"name": "Review tools", "tools": ["calculator"]}
    one = call(base, REGISTRY, method="POST", status=201, payload=draft)
    another = call(base, REGISTRY + "?workspace_id=team", method="POST", status=201,
                   payload={**draft, "tools": ["todo_list"]})
    path = f"{REGISTRY}/{one['id']}"
    assert call(base, REGISTRY) == [one]
    assert call(base, REGISTRY + "?workspace_id=team") == [another]
    call(base, REGISTRY, method="POST", status=409, payload={**draft, "name": "review tools"})
    call(base, REGISTRY, method="POST", status=400, payload={"name": "Bad", "tools": ["not_in_catalog"]})
    call(base, path + "?workspace_id=team", method="PUT", status=404,
         payload={**draft, "expected_revision": 1})
    changed = call(base, path, method="PUT", payload={**draft, "tools": [], "expected_revision": 1})
    assert changed["revision"] == 2 and changed["tools"] == []
    call(base, path, method="PUT", status=409, payload={**draft, "expected_revision": 1})
    call(base, path + "?revision=1", method="DELETE", status=409)
    return changed, another


def check_roles(binary, database, folder):
    config = folder / "members.json"
    members = [new_member(binary, role, role) for role in ("owner", "editor", "viewer")]
    config.touch(mode=0o600)
    config.write_text(json.dumps([member for member, _ in members]))
    with patch.dict(os.environ, {"REDDINGTON_AUTH_FILE": str(config)}), launch(binary, database) as base:
        authorized(base, REGISTRY, status=401)
        editor, viewer = [authorized(base, "/api/session", method="POST",
                                     payload={"id": member["id"], "token": secret})["token"]
                          for member, secret in members[1:]]
        draft = {"name": "Editor tools", "tools": ["calculator"]}
        saved = authorized(base, REGISTRY, token=editor, method="POST", status=201, payload=draft)
        assert authorized(base, REGISTRY, token=viewer) == [saved]
        path = f"{REGISTRY}/{saved['id']}"
        authorized(base, REGISTRY, token=viewer, method="POST", status=403, payload=draft)
        authorized(base, path, token=viewer, method="PUT", status=403, payload={
            **draft, "expected_revision": 1,
        })
        authorized(base, path + "?revision=1", token=viewer, method="DELETE", status=403)
        assert authorized(base, REGISTRY, token=editor) == [saved]


def main():
    with TemporaryDirectory() as folder, model_fixture() as (_, url):
        database = Path(folder) / "toolsets.sqlite"
        binary = test_binary()
        with launch(binary, database) as base:
            provider(base, PROVIDER, url)
            call(base, "/api/agent-profiles", method="POST", status=201, payload={
                "id": PROFILE, "name": "Fixture profile", "harness": "openai_compatible",
                "provider_id": PROVIDER, "allowed_tools": [],
            })
            save(base, workflow(FLOW))
            if "--browser" in sys.argv:
                script = Path(__file__).parent / "e2e" / "phase204_named_agent_toolsets.cjs"
                subprocess.run(["node", str(script)], check=True, timeout=110,
                               env={**os.environ, "REDDINGTON_PHASE204_BASE": base})
                result = run_to_end(base, FLOW)
                worker = next(step for step in result["steps"] if step["node_id"] == "worker")
                assert worker["output"]["reply"] == "Fixture calculated forty-two.", result
                assert chat(base, FLOW) == "Fixture calculated forty-two."
                print(json.dumps({"studio_phase204_named_agent_toolsets_browser": "passed"}))
                return
            changed, another = endpoints(base)
        with launch(binary, database) as base:
            assert call(base, REGISTRY) == [changed]
            assert call(base, REGISTRY + "?workspace_id=team") == [another]
            call(base, f"{REGISTRY}/{changed['id']}?revision=2", method="DELETE", status=204)
            assert call(base, REGISTRY) == []
            assert call(base, REGISTRY + "?workspace_id=team") == [another]
        check_roles(binary, database, Path(folder))
    print(json.dumps({"studio_phase204_named_agent_toolsets": "passed"}))


if __name__ == "__main__":
    main()
