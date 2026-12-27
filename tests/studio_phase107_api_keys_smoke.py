"""API keys for programs, against a real server with sign-in on: the command
line makes a key and writes only its hash, the key works as a bearer token
with its role, ends at its date, and stops at once when it is removed or
changed. No key ever reaches a reply, the audit log or the database."""

import hashlib
import json
import os
import sqlite3
import stat
import subprocess
import sys
import time
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary

FLOW = {"schema_version": 26, "id": "keys-flow", "name": "Keys flow", "permission_mode": "auto",
        "nodes": [{"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
                  {"id": "result", "kind": "set", "fields": {"checked": True}}],
        "edges": [{"from": "start", "from_port": "main", "to": "result", "to_port": "main"}]}
DAY_MS = 86_400_000


def call(base, path, *, token=None, method="GET", payload=None, status=200, text=False):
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
        if text:
            return data.decode()
        return json.loads(data) if data else None


def cli(binary, *arguments, code=0):
    out = subprocess.run([str(binary), *arguments], capture_output=True, text=True, timeout=20)
    assert out.returncode == code, (arguments, out.returncode, out.stdout, out.stderr)
    return json.loads(out.stdout) if code == 0 else out.stderr


def members(base, owner):
    return {member["id"]: member for member in call(base, "/api/access/members", token=owner)["members"]}


def main():
    binary = test_binary()
    with TemporaryDirectory() as tmp:
        auth = Path(tmp) / "members.json"
        database = Path(tmp) / "phase107.sqlite"
        os.environ["REDDINGTON_AUTH_FILE"] = str(auth)
        try:
            # ---- The command line: a key needs an owner first, a role it may have and a sane length. ----
            assert "create the owner first" in cli(binary, "api-key", "ci", "editor", "--write", code=64)
            assert not auth.exists()
            olga = cli(binary, "auth-entry", "olga", "owner", "--write")["token"]
            before = auth.read_text()
            for arguments, why in (
                (("ci", "owner", "--write"), "must be editor or viewer"),
                (("ci", "profile", "--write"), "must be editor or viewer"),
                (("ci", "viewer", "--days", "0", "--write"), "--days must be from 1 to 3650"),
                (("ci", "viewer", "--days", "3651", "--write"), "--days must be from 1 to 3650"),
                (("ci", "viewer", "--days", "soon", "--write"), "--days takes a whole number"),
                (("ci", "viewer"), "end with --write"),
                (("ci", "viewer", "--days", "30"), "end with --write"),
                (("olga", "viewer", "--write"), "already exists"),
                (("bad name", "viewer", "--write"), "letters, digits"),
            ):
                assert why in cli(binary, "api-key", *arguments, code=64), (arguments, why)
                assert auth.read_text() == before, arguments
            made_at = int(time.time() * 1000)
            ci = cli(binary, "api-key", "ci", "editor", "--write")
            scraper = cli(binary, "api-key", "scraper", "viewer", "--days", "30", "--write")
            assert ci["api_key"] is True and ci["role"] == "editor" and ci["expires_ms"] is None, ci
            assert abs(scraper["expires_ms"] - (made_at + 30 * DAY_MS)) < 60_000, scraper
            assert "already exists" in cli(binary, "api-key", "ci", "viewer", "--write", code=64)
            keys = {"ci": ci["token"], "scraper": scraper["token"]}
            assert all(len(key) == 64 for key in keys.values()) and len(set(keys.values())) == 2
            # The file is private and holds the hash of each key, never the key.
            assert stat.S_IMODE(auth.stat().st_mode) == 0o600, oct(auth.stat().st_mode)
            stored = auth.read_text()
            entries = {entry["id"]: entry for entry in json.loads(stored)}
            for name, key in keys.items():
                assert key not in stored, name
                assert entries[name]["token_sha256"] == hashlib.sha256(key.encode()).hexdigest()
            assert "api_key" not in entries["olga"], entries["olga"]
            assert entries["ci"]["api_key"]["expires_ms"] is None
            assert entries["scraper"]["api_key"]["expires_ms"] == scraper["expires_ms"]

            with launch(binary, database) as base:
                owner = call(base, "/api/session", method="POST", payload={"id": "olga", "token": olga})["token"]
                call(base, "/api/workflows", token=owner, method="POST", status=201,
                     payload={"expected_revision": None, "workflow": FLOW})

                # ---- A key works as a bearer token with its role, with no sign-in step. ----
                assert call(base, "/api/access", token=keys["scraper"])["can"] == {"read": True, "edit": False, "admin": False}
                me = call(base, "/api/access", token=keys["ci"])
                assert me["actor"] == "ci" and me["role"] == "editor", me
                assert me["can"] == {"read": True, "edit": True, "admin": False}, me
                # The monitoring page of Phase 106 is what a read-only key is for.
                page = call(base, "/api/system/metrics", token=keys["scraper"], text=True)
                assert "reddington_info{" in page and "# TYPE reddington_runs gauge" in page, page[:400]
                assert any(flow["id"] == "keys-flow" for flow in call(base, "/api/workflows", token=keys["scraper"]))
                denied = call(base, "/api/runs", token=keys["scraper"], method="POST", status=403,
                              payload={"workflow_id": "keys-flow", "input": {}})
                assert denied["message"] == "Your role is viewer; this action needs the editor role", denied
                call(base, "/api/workflows/keys-flow", token=keys["scraper"], method="DELETE", status=403)
                # An editor key builds and runs; what it does is recorded under its name.
                run_id = call(base, "/api/runs", token=keys["ci"], method="POST", status=202,
                              payload={"workflow_id": "keys-flow", "input": {}})["run_id"]
                deadline = time.time() + 30
                while time.time() < deadline:
                    run = call(base, f"/api/runs/{run_id}", token=keys["scraper"])
                    if run["state"] in {"succeeded", "dead_letter", "cancelled"}:
                        break
                    time.sleep(0.05)
                assert run["state"] == "succeeded", run
                call(base, "/api/variables", token=keys["ci"], method="POST", status=201, payload={
                    "id": "keys-var", "key": "KEYS_NOTE", "value": "set by a key", "description": ""})
                # No key owns the instance: members, audit and configuration stay with people.
                for key in keys.values():
                    for method, path, payload in (("GET", "/api/audit", None), ("GET", "/api/access/members", None),
                                                  ("POST", "/api/access/members/reload", {}),
                                                  ("DELETE", "/api/access/members/scraper", None),
                                                  ("POST", "/api/system/self-check", {}),
                                                  ("POST", "/api/workflows/keys-flow/publish", {})):
                        call(base, path, token=key, method=method, payload=payload, status=403)
                # A key is not a password: it does not sign in, and a wrong key is just refused.
                for name, key in keys.items():
                    call(base, "/api/session", method="POST", payload={"id": name, "token": key}, status=401)
                for wrong in ("0" * 64, keys["ci"][:-1] + ("0" if keys["ci"][-1] != "0" else "1"), keys["ci"].upper() + "x", olga):
                    call(base, "/api/access", token=wrong, status=401)
                call(base, "/api/access", status=401)

                # ---- The owner sees the keys with the people, and nothing secret about them. ----
                listed = members(base, owner)
                assert set(listed) == {"olga", "ci", "scraper"}, listed
                assert "api_key" not in listed["olga"]
                assert listed["ci"]["role"] == "editor" and listed["ci"]["signed_in"] is True
                assert listed["ci"]["api_key"]["expires_ms"] is None and listed["ci"]["api_key"]["expired"] is False
                assert listed["scraper"]["api_key"]["expires_ms"] == scraper["expires_ms"]
                raw = call(base, "/api/access/members", token=owner, text=True)
                assert "sha256" not in raw and not [key for key in keys.values() if key in raw]

                # ---- A change of role holds from the next request; a key cannot be made an owner. ----
                refused = call(base, "/api/access/members/ci", token=owner, method="PATCH", payload={"role": "owner"}, status=400)
                assert "not an owner" in json.dumps(refused), refused
                assert call(base, "/api/access", token=keys["ci"])["role"] == "editor"
                call(base, "/api/access/members/ci", token=owner, method="PATCH", payload={"role": "viewer"})
                assert call(base, "/api/access", token=keys["ci"])["role"] == "viewer"
                call(base, "/api/runs", token=keys["ci"], method="POST", status=403,
                     payload={"workflow_id": "keys-flow", "input": {}})
                call(base, "/api/access/members/ci", token=owner, method="PATCH", payload={"role": "editor"})
                call(base, "/api/runs", token=keys["ci"], method="POST", status=202,
                     payload={"workflow_id": "keys-flow", "input": {}})

                # ---- A key made while the server runs works once an owner reloads the members. ----
                late = cli(binary, "api-key", "late", "viewer", "--days", "1", "--write")["token"]
                call(base, "/api/access", token=late, status=401)
                change = call(base, "/api/access/members/reload", token=owner, method="POST", payload={})["changes"]
                assert change["added"] == ["late"] and not change["removed"] and not change["changed"], change
                assert call(base, "/api/access", token=late)["actor"] == "late"
                # The reload ended nobody else's access.
                assert call(base, "/api/access", token=keys["ci"])["role"] == "editor"
                assert call(base, "/api/access", token=owner)["actor"] == "olga"

                # ---- A key ends at its date, also in the middle of being used. ----
                brief = "5" * 63 + "e"
                now = int(time.time() * 1000)
                on_disk = json.loads(auth.read_text())
                on_disk.append({"id": "brief", "role": "viewer", "profile": None, "memory_affiliation": None,
                                "token_sha256": hashlib.sha256(brief.encode()).hexdigest(),
                                "api_key": {"created_ms": now, "expires_ms": now + 2_500}})
                auth.write_text(json.dumps(on_disk))
                auth.chmod(0o600)
                call(base, "/api/access/members/reload", token=owner, method="POST", payload={})
                assert call(base, "/api/access", token=brief)["actor"] == "brief"
                assert members(base, owner)["brief"]["api_key"]["expired"] is False
                time.sleep(max(0.0, (now + 2_700) / 1000 - time.time()))
                call(base, "/api/access", token=brief, status=401)
                call(base, "/api/system/metrics", token=brief, status=401)
                ended = members(base, owner)["brief"]
                assert ended["api_key"]["expired"] is True and ended["signed_in"] is False, ended
                # Its neighbours go on.
                call(base, "/api/system/metrics", token=keys["scraper"], text=True)

                # ---- Removing a key ends its access at once. ----
                call(base, "/api/access/members/scraper", token=owner, method="DELETE")
                call(base, "/api/system/metrics", token=keys["scraper"], status=401)
                call(base, "/api/access", token=keys["scraper"], status=401)
                assert "scraper" not in members(base, owner)
                assert "scraper" not in {entry["id"] for entry in json.loads(auth.read_text())}
                assert call(base, "/api/access", token=keys["ci"])["role"] == "editor"

                # ---- The audit log names the key as the actor and holds no key. ----
                audit = call(base, "/api/audit?limit=200", token=owner)["events"]
                assert any(event["actor"] == "ci" and event["entity_id"] == "keys-var" for event in audit), \
                    [(event["actor"], event["entity_id"]) for event in audit]
                changes = [(event["actor"], event["action"], event["entity_id"]) for event in audit
                           if event["entity_id"].startswith("member:")]
                for expected in (("olga", "update", "member:ci"), ("olga", "update", "member:all"),
                                 ("olga", "delete", "member:scraper")):
                    assert expected in changes, (expected, changes)
                raw = call(base, "/api/audit?limit=200", token=owner, text=True)
                secrets = [*keys.values(), late, brief, olga, owner]
                assert not [secret for secret in secrets if secret in raw]

            # ---- A restart keeps the keys: they are in the file, like the people. ----
            with launch(binary, database) as base:
                assert call(base, "/api/access", token=keys["ci"])["actor"] == "ci"
                assert call(base, "/api/access", token=late)["role"] == "viewer"
                call(base, "/api/access", token=keys["scraper"], status=401)
                call(base, "/api/access", token=brief, status=401)

            blob = b"".join(path.read_bytes() for path in Path(tmp).glob("*.sqlite*"))
            assert not [secret for secret in secrets if secret.encode() in blob], "a key reached SQLite"
            assert not [secret for secret in (*keys.values(), late, olga) if secret in auth.read_text()]
            with sqlite3.connect(database) as connection:
                assert connection.execute("PRAGMA user_version").fetchone()[0] == 66
        finally:
            del os.environ["REDDINGTON_AUTH_FILE"]

        # ---- Without sign-in nothing changes: there are no keys, and no request needs one. ----
        assert "REDDINGTON_AUTH_FILE is unset" in cli(binary, "api-key", "ci", "viewer", "--write", code=64)
        with launch(binary, Path(tmp) / "open.sqlite") as base:
            assert call(base, "/api/access")["role"] == "owner"
            assert call(base, "/api/access", token="0" * 64)["role"] == "owner"

    print(json.dumps({"studio_phase107_api_keys": "passed"}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
