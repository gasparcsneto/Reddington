"""Exercise optional sign-in with owner, editor and viewer roles, the route
policy that separates them, and the actor recorded in the audit log."""

import json
import os
import sqlite3
import subprocess
import sys
import time
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary

FLOW = {"schema_version": 26, "id": "roles-flow", "name": "Roles flow", "permission_mode": "auto",
        "nodes": [{"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
                  {"id": "result", "kind": "set", "fields": {"checked": True}}],
        "edges": [{"from": "start", "from_port": "main", "to": "result", "to_port": "main"}]}


def call(base, path, *, token=None, method="GET", payload=None, status=200, raw=False):
    headers = {"Content-Type": "application/json"} if payload is not None else {}
    if token:
        headers["Authorization"] = f"Bearer {token}"
    body = None if payload is None else json.dumps(payload).encode()
    try:
        response = urlopen(Request(base + path, body, headers, method=method), timeout=30)
    except HTTPError as error:
        response = error
    with response:
        data = response.read()
        assert response.status == status, (method, path, response.status, status, data[:300])
        if raw:
            return data.decode()
        return json.loads(data) if data else None


def new_member(binary, member_id, role):
    """Creates a member with the CLI: the entry for the auth file plus its sign-in token."""
    out = subprocess.run([str(binary), "auth-entry", member_id, role], capture_output=True, text=True, timeout=20)
    assert out.returncode == 0, out.stderr
    made = json.loads(out.stdout)
    assert len(made["token"]) == 64 and made["token"] not in json.dumps(made["entry"]), made["entry"]
    return made["entry"], made["token"]


def main():
    binary = test_binary()
    os.environ.pop("REDDINGTON_AUTH_FILE", None)
    with TemporaryDirectory() as tmp:
        database = Path(tmp) / "phase41.sqlite"

        # ---- Sign-in is optional: without an auth file the local user is the owner. ----
        with launch(binary, database) as base:
            assert call(base, "/api/session") == {"required": False}
            me = call(base, "/api/access")
            assert me["auth_required"] is False and me["role"] == "owner" and me["actor"] == "local-operator", me
            assert me["can"] == {"read": True, "edit": True, "admin": True}, me
            assert [item["role"] for item in me["roles"]] == ["owner", "editor", "viewer"], me
            assert call(base, "/api/access/members") == {"auth_required": False, "members": []}
            call(base, "/api/workflows", method="POST", status=201,
                 payload={"expected_revision": None, "workflow": {**FLOW, "id": "local-flow"}})
            local = call(base, "/api/audit?limit=50")["events"]
            assert {(e["actor"], e["actor_role"]) for e in local} == {("local-operator", "owner")}, local

        # ---- With an auth file every request needs a session and a role. ----
        bad = subprocess.run([str(binary), "auth-entry", "eve", "admin"], capture_output=True, text=True, timeout=20)
        assert bad.returncode == 64 and "owner, editor or viewer" in bad.stderr, bad
        entries, tokens = [], {}
        for member_id, role in (("olga", "owner"), ("edu", "editor"), ("vera", "viewer")):
            entry, tokens[member_id] = new_member(binary, member_id, role)
            entries.append(entry)
        auth = Path(tmp) / "auth.json"
        auth.touch(mode=0o600)
        auth.write_text(json.dumps(entries))
        os.environ["REDDINGTON_AUTH_FILE"] = str(auth)
        replies = []
        try:
            with launch(binary, database) as base:
                assert call(base, "/api/session") == {"required": True}
                for path in ("/api/workflows", "/api/access", "/api/audit"):
                    call(base, path, status=401)
                call(base, "/api/session", method="POST", status=401, payload={"id": "edu", "token": tokens["vera"]})

                sessions = {}
                for member_id, role in (("olga", "owner"), ("edu", "editor"), ("vera", "viewer")):
                    signed = call(base, "/api/session", method="POST", payload={"id": member_id, "token": tokens[member_id]})
                    assert signed["studio_role"] == role, signed
                    sessions[member_id] = signed["token"]
                owner, editor, viewer = sessions["olga"], sessions["edu"], sessions["vera"]

                def api(token, path, **kwargs):
                    reply = call(base, path, token=token, **kwargs)
                    replies.append(reply)
                    return reply

                assert api(viewer, "/api/access")["can"] == {"read": True, "edit": False, "admin": False}
                assert api(editor, "/api/access")["can"] == {"read": True, "edit": True, "admin": False}
                whoami = api(owner, "/api/access")
                assert whoami["actor"] == "olga" and whoami["can"]["admin"] is True, whoami

                # Viewer: reads, changes nothing.
                assert any(w["id"] == "local-flow" for w in api(viewer, "/api/workflows")), "viewer cannot list workflows"
                api(viewer, "/api/workflows/local-flow")
                api(viewer, "/api/system/health")
                api(viewer, "/api/model-providers")
                denied = api(viewer, "/api/workflows", method="POST", status=403,
                             payload={"expected_revision": None, "workflow": FLOW})
                assert denied["message"] == "Your role is viewer; this action needs the editor role", denied
                api(viewer, "/api/runs", method="POST", status=403, payload={"workflow_id": "local-flow", "input": {}})
                api(viewer, "/api/workflows/local-flow", method="DELETE", status=403)
                api(viewer, "/api/chat/sessions", method="POST", status=403, payload={"title": "x"})
                # Configuration is readable (names of environment variables, never values)...
                for path in ("/api/credentials", "/api/channels", "/api/integrations/oauth", "/api/mcp-connectors"):
                    api(viewer, path)
                # ...but the audit log, the member list and operator-only surfaces are not.
                for path in ("/api/audit", "/api/access/members", "/api/mcp/catalog"):
                    api(viewer, path, status=403)
                api(viewer, "/api/inference", method="POST", status=403, payload={"prompt": "hi"})

                # Editor: builds and runs, but cannot change how the instance is configured.
                api(editor, "/api/workflows", method="POST", status=201,
                    payload={"expected_revision": None, "workflow": FLOW})
                run_id = api(editor, "/api/runs", method="POST", status=202,
                             payload={"workflow_id": "roles-flow", "input": {}})["run_id"]
                deadline = time.time() + 30
                while time.time() < deadline:
                    run = api(viewer, f"/api/runs/{run_id}")
                    if run["state"] in {"succeeded", "dead_letter", "cancelled"}:
                        break
                    time.sleep(0.05)
                assert run["state"] == "succeeded", run
                api(editor, "/api/variables", method="POST", status=201, payload={
                    "id": "roles-var", "key": "ROLES_NOTE", "value": "visible", "description": "set by the editor"})
                api(editor, "/api/credentials")
                api(editor, "/api/channels")
                credential = {"id": "roles-bearer", "name": "Roles bearer", "kind": "bearer_token",
                              "env_var_name": "PHASE41_HTTP_TOKEN"}
                owner_only = [
                    ("POST", "/api/credentials", credential),
                    ("POST", "/api/model-providers", {"id": "x"}),
                    ("POST", "/api/mcp-connectors", {"id": "x"}),
                    ("POST", "/api/integrations/plugins", {"manifest_version": 1}),
                    ("POST", "/api/channels", {"id": "x"}),
                    ("POST", "/api/workspaces", {"id": "x", "name": "X"}),
                    ("POST", "/api/workflows/roles-flow/publish", {}),
                    ("POST", "/api/system/self-check", {}),
                    ("GET", "/api/audit", None),
                    ("GET", "/api/access/members", None),
                    ("GET", "/api/mcp/catalog", None),
                ]
                for method, path, payload in owner_only:
                    denied = api(editor, path, method=method, payload=payload, status=403)
                    assert denied["message"] == "Your role is editor; this action needs the owner role", (path, denied)

                # Owner: everything, including the audit log, which names who did what.
                api(owner, "/api/credentials", method="POST", status=201, payload=credential)
                members = api(owner, "/api/access/members")
                assert [(m["id"], m["role"], m["signed_in"]) for m in members["members"]] == [
                    ("edu", "editor", True), ("olga", "owner", True), ("vera", "viewer", True)], members
                assert "token_sha256" not in json.dumps(members), members
                audit = api(owner, "/api/audit?limit=100")["events"]
                by = {(e["entity_type"], e["entity_id"], e["action"]): (e["actor"], e["actor_role"]) for e in audit}
                assert by[("workflow", "roles-flow", "create")] == ("edu", "editor"), by
                assert by[("variable", "roles-var", "create")] == ("edu", "editor"), by
                assert by[("credential", "roles-bearer", "create")] == ("olga", "owner"), by
                assert by[("workflow", "local-flow", "create")] == ("local-operator", "owner"), by
                assert "vera" not in {e["actor"] for e in audit}, "a viewer changed something"
                mine = api(owner, "/api/audit?actor=edu")["events"]
                assert mine and {e["actor"] for e in mine} == {"edu"}, mine
                csv = call(base, "/api/audit?format=csv&actor=olga", token=owner, raw=True)
                assert csv.splitlines()[0].endswith(",created_at,actor,actor_role"), csv[:200]
                assert csv.splitlines()[1].endswith(",olga,owner"), csv

                # Signing out ends the session; a new sign-in replaces the previous one.
                call(base, "/api/session", token=viewer, method="DELETE")
                call(base, "/api/workflows", token=viewer, status=401)
                again = call(base, "/api/session", method="POST", payload={"id": "edu", "token": tokens["edu"]})["token"]
                call(base, "/api/workflows", token=editor, status=401)
                api(again, "/api/workflows")

                # Secret hygiene: no sign-in token, session token or verifier in any reply.
                text = json.dumps(replies)
                secrets = list(tokens.values()) + list(sessions.values()) + [e["token_sha256"] for e in entries]
                assert not [secret for secret in secrets if secret in text], "a token leaked into an API reply"
            blob = b"".join(path.read_bytes() for path in Path(tmp).glob("phase41.sqlite*"))
            for secret in secrets + [again]:
                assert secret.encode() not in blob, "a token was written to SQLite"
        finally:
            os.environ.pop("REDDINGTON_AUTH_FILE", None)
        with sqlite3.connect(database) as connection:
            version = connection.execute("PRAGMA user_version").fetchone()[0]
            assert version == 58, version
            columns = {row[1] for row in connection.execute("PRAGMA table_info(audit_events)")}
            assert {"actor", "actor_role"} <= columns, columns
    print(json.dumps({"studio_phase41_access_roles": "passed"}))


if __name__ == "__main__":
    sys.exit(main())
