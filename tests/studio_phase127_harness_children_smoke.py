"""Explicit child ACP threads: no inherited authority or context."""
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path
from tempfile import mkdtemp

from server_harness import launch, test_binary
from studio_phase41_access_roles_smoke import call as role_call, new_member
from studio_phase118_harness_queue_smoke import wait_for
from studio_phase56_harness_chat_smoke import (
    call, environment, provider, restore, thread, turn,
)


def main():
    tmp = Path(mkdtemp(prefix="reddington-p127-", dir="/var/lib" if os.geteuid() == 0 else None))
    try:
        tmp.chmod(0o755)
        workspace = tmp / "workspace"
        workspace.mkdir()
        fixture = tmp / "fixture.py"
        shutil.copy(Path(__file__).with_name("fake_acp_harness.py"), fixture)
        fixture.chmod(0o755)
        config = tmp / "harnesses.json"
        config.write_text(json.dumps({"harnesses": [
            {"id": "fake", "name": "Fake harness", "command": [sys.executable, str(fixture)]},
            {"id": "other", "name": "Other fake harness", "command": [sys.executable, str(fixture)]},
        ]}))
        config.chmod(0o600)
        saved = environment(tmp, config, workspace)
        database = tmp / "studio.db"
        try:
            with launch(test_binary(), database) as base:
                provider(base, "phase127-first", "fake")
                provider(base, "phase127-second", "other")
                parent = thread(base, "phase127-first", system_prompt="Parent persona")
                route = f"/api/chat/sessions/{parent}/harness/children"
                call(base, f"/api/chat/sessions/{parent}/harness", method="PATCH",
                     payload={"permission_mode": "full_access"})
                turn(base, parent, "Parent marker")
                child = call(base, route, method="POST", status=201, payload={
                    "title": "Independent child", "provider_id": "phase127-second"})
                child_id = child["id"]
                assert child["parent_session_id"] == parent
                assert child["provider_id"] == "phase127-second"
                assert "system_prompt" not in child
                assert "forked_from_message_id" not in child
                assert call(base, f"/api/chat/sessions/{child_id}")["messages"] == []
                child_state = call(base, f"/api/chat/sessions/{child_id}/harness")
                assert child_state["permission_mode"] == "manual", child_state
                assert child_state["thread"] is None and child_state["sandbox"] is None
                assert not child_state["running"]
                children = call(base, route)["children"]
                assert children == [{"id": child_id, "title": "Independent child",
                                     "provider_id": "phase127-second", "running": False,
                                     "last_turn_state": None}], children
                call(base, route, method="POST", status=400, payload={
                    "title": "Not ACP", "provider_id": "llama-local"})
                call(base, f"/api/chat/sessions/{child_id}/harness/children",
                     method="POST", status=400, payload={
                         "title": "Nested", "provider_id": "phase127-first"})
                stream, _, _ = turn(base, child_id, "Child marker")
                assert stream.named("session")[0]["resumed"] is False
                assert stream.named("harness")[0]["permission_mode"] == "manual"
                def completed():
                    item = call(base, route)["children"][0]
                    return item if item["last_turn_state"] == "completed" and not item["running"] else None

                assert wait_for(completed)["id"] == child_id
                keys = [row["session_key"] for row in call(base, "/api/sandboxes")["sandboxes"]]
                assert parent in keys and child_id in keys and parent != child_id
            with launch(test_binary(), database) as base:
                assert [x["id"] for x in call(base, route)["children"]] == [child_id]
                assert call(base, f"/api/chat/sessions/{child_id}/harness")["permission_mode"] == "manual"
                if "--browser" in sys.argv:
                    subprocess.run(["node", str(Path(__file__).with_name("e2e") / "phase127_children.cjs")],
                                   env={**os.environ, "REDDINGTON_CHILD_TEST": json.dumps({
                                       "base": base, "parent": parent, "existing": child_id})},
                                   timeout=90, check=True)

            # The ordinary Studio role guard remains in effect for the new endpoint.
            entries, tokens = [], {}
            for member, role in (("child-owner", "owner"), ("child-editor", "editor"), ("child-viewer", "viewer")):
                entry, tokens[member] = new_member(test_binary(), member, role)
                entries.append(entry)
            authority = tmp / "members.json"
            authority.touch(mode=0o600)
            authority.write_text(json.dumps(entries))
            previous_auth = os.environ.get("REDDINGTON_AUTH_FILE")
            os.environ["REDDINGTON_AUTH_FILE"] = str(authority)
            try:
                with launch(test_binary(), database) as base:
                    role_call(base, route, status=401)
                    sessions = {}
                    for member, token in tokens.items():
                        sessions[member] = role_call(base, "/api/session", method="POST",
                                                     payload={"id": member, "token": token})["token"]
                    viewer, editor = sessions["child-viewer"], sessions["child-editor"]
                    before = role_call(base, route, token=viewer)["children"]
                    role_call(base, route, token=viewer, method="POST", status=403, payload={
                        "title": "Denied child", "provider_id": "phase127-first"})
                    assert role_call(base, route, token=viewer)["children"] == before
                    approved = role_call(base, route, token=editor, method="POST", status=201, payload={
                        "title": "Editor child", "provider_id": "phase127-first"})
                    assert approved["parent_session_id"] == parent
                    state = role_call(base, f"/api/chat/sessions/{approved['id']}/harness", token=editor)
                    assert state["permission_mode"] == "manual" and state["thread"] is None
            finally:
                if previous_auth is None:
                    os.environ.pop("REDDINGTON_AUTH_FILE", None)
                else:
                    os.environ["REDDINGTON_AUTH_FILE"] = previous_auth
        finally:
            restore(saved)
    finally:
        shutil.rmtree(tmp)
    print(json.dumps({"studio_phase127_harness_children": "passed"}))


if __name__ == "__main__":
    main()
