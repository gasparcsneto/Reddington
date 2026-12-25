"""Manage sign-in members while the server runs: add with the CLI and reload,
change a role, remove a member. Tokens never travel over HTTP."""

import json
import os
import sqlite3
import stat
import subprocess
import sys
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary


def call(base, path, *, token=None, method="GET", payload=None, status=200):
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
        return (json.loads(data) if data else None), data.decode()


def add(binary, member, role, code=0):
    """`reddington auth-entry <id> <role> --write` appends the member to the sign-in file."""
    out = subprocess.run([str(binary), "auth-entry", member, role, "--write"], capture_output=True, text=True, timeout=20)
    assert out.returncode == code, (out.returncode, out.stderr)
    return json.loads(out.stdout)["token"] if code == 0 else out.stderr


def sign_in(base, member, token, status=200):
    reply, _ = call(base, "/api/session", method="POST", payload={"id": member, "token": token}, status=status)
    return reply["token"] if status == 200 else None


def roles(reply):
    return {member["id"]: member["role"] for member in reply["members"]}


def main():
    binary = test_binary()
    with TemporaryDirectory() as tmp:
        auth = Path(tmp) / "members.json"
        os.environ["REDDINGTON_AUTH_FILE"] = str(auth)
        try:
            # The first member must be an owner; the CLI creates a private file.
            assert "first member must be an owner" in add(binary, "edu", "editor", code=64)
            assert not auth.exists()
            tokens = {"olga": add(binary, "olga", "owner")}
            assert stat.S_IMODE(auth.stat().st_mode) == 0o600, oct(auth.stat().st_mode)
            tokens["edu"] = add(binary, "edu", "editor")
            assert "already exists" in add(binary, "edu", "viewer", code=64)
            assert "owner, editor or viewer" in add(binary, "eve", "admin", code=64)
            stored = auth.read_text()
            assert not [value for value in tokens.values() if value in stored], "a token was written to the file"

            database = Path(tmp) / "phase47.sqlite"
            with launch(binary, database) as base:
                olga = sign_in(base, "olga", tokens["olga"])
                edu = sign_in(base, "edu", tokens["edu"])
                listed, _ = call(base, "/api/access/members", token=olga)
                assert roles(listed) == {"olga": "owner", "edu": "editor"}, listed

                # A member added while the server runs signs in after an owner reloads.
                tokens["vera"] = add(binary, "vera", "viewer")
                sign_in(base, "vera", tokens["vera"], status=401)
                call(base, "/api/access/members/reload", token=edu, method="POST", payload={}, status=403)
                reloaded, raw = call(base, "/api/access/members/reload", token=olga, method="POST", payload={})
                assert reloaded["changes"] == {"added": ["vera"], "removed": [], "changed": []}, reloaded
                assert roles(reloaded) == {"olga": "owner", "edu": "editor", "vera": "viewer"}, reloaded
                assert "token" not in raw and "sha256" not in raw, raw
                vera = sign_in(base, "vera", tokens["vera"])
                call(base, "/api/variables", token=vera, method="POST", status=403,
                     payload={"id": "v1", "key": "TEAM", "value": "x"})
                # Reloading an unchanged file changes nothing and keeps sessions.
                again, _ = call(base, "/api/access/members/reload", token=olga, method="POST", payload={})
                assert again["changes"] == {"added": [], "removed": [], "changed": []}, again
                call(base, "/api/access", token=vera)

                # Changing a role takes effect at once, ends that member's session and is written to the file.
                call(base, "/api/access/members/vera", token=edu, method="PATCH", payload={"role": "editor"}, status=403)
                call(base, "/api/access/members/vera", token=olga, method="PATCH", payload={"role": "admin"}, status=400)
                call(base, "/api/access/members/ghost", token=olga, method="PATCH", payload={"role": "editor"}, status=404)
                changed, _ = call(base, "/api/access/members/vera", token=olga, method="PATCH", payload={"role": "editor"})
                assert roles(changed)["vera"] == "editor", changed
                call(base, "/api/access", token=vera, status=401)
                vera = sign_in(base, "vera", tokens["vera"])
                call(base, "/api/variables", token=vera, method="POST", status=201,
                     payload={"id": "v1", "key": "TEAM", "value": "x"})
                call(base, "/api/access", token=edu)  # other sessions are untouched
                on_disk = {entry["id"]: entry["role"] for entry in json.loads(auth.read_text())}
                assert on_disk == {"olga": "operator", "edu": "editor", "vera": "editor"}, on_disk
                assert stat.S_IMODE(auth.stat().st_mode) == 0o600
                assert not list(Path(tmp).glob("members.json.tmp-*")), "a temporary file was left behind"

                # Nobody edits their own membership, so one owner always remains.
                for method, payload in (("PATCH", {"role": "viewer"}), ("DELETE", None)):
                    refused, _ = call(base, "/api/access/members/olga", token=olga, method=method, payload=payload, status=400)
                    assert "your own membership" in refused["message"], refused

                # Removing a member ends their session and their sign-in.
                removed, _ = call(base, "/api/access/members/edu", token=olga, method="DELETE")
                assert roles(removed) == {"olga": "owner", "vera": "editor"}, removed
                call(base, "/api/access", token=edu, status=401)
                sign_in(base, "edu", tokens["edu"], status=401)
                assert "edu" not in auth.read_text()

                # A second owner can be promoted, and can then demote the first.
                call(base, "/api/access/members/vera", token=olga, method="PATCH", payload={"role": "owner"})
                vera = sign_in(base, "vera", tokens["vera"])
                call(base, "/api/access/members/olga", token=vera, method="PATCH", payload={"role": "viewer"})
                call(base, "/api/access/members", token=olga, status=401)
                olga = sign_in(base, "olga", tokens["olga"])
                call(base, "/api/access/members", token=olga, status=403)

                # A broken or unsafe file is refused and the running members stay as they were.
                good = auth.read_text()
                auth.write_text("not json")
                broken, _ = call(base, "/api/access/members/reload", token=vera, method="POST", payload={}, status=400)
                assert "invalid" in broken["message"], broken
                auth.write_text(json.dumps([entry for entry in json.loads(good) if entry["id"] != "vera"]))
                locked_out, _ = call(base, "/api/access/members/reload", token=vera, method="POST", payload={}, status=400)
                assert "remain an owner" in locked_out["message"] or "at least one operator" in locked_out["message"], locked_out
                auth.write_text(good)
                auth.chmod(0o644)
                call(base, "/api/access/members/reload", token=vera, method="POST", payload={}, status=400)
                auth.chmod(0o600)
                steady, _ = call(base, "/api/access/members", token=vera)
                assert roles(steady) == {"olga": "viewer", "vera": "owner"}, steady

                # Every change is in the audit log with who made it, and without any token.
                events, raw = call(base, "/api/audit?limit=100", token=vera)
                members = [(e["actor"], e["action"], e["entity_id"]) for e in events["events"] if e["entity_id"].startswith("member:")]
                for expected in (("olga", "update", "member:all"), ("olga", "update", "member:vera"),
                                 ("olga", "delete", "member:edu"), ("vera", "update", "member:olga")):
                    assert expected in members, (expected, members)
                assert not [value for value in tokens.values() if value in raw]
            blob = b"".join(path.read_bytes() for path in Path(tmp).glob("*.sqlite*"))
            assert not [value for value in tokens.values() if value.encode() in blob], "a token reached SQLite"
            with sqlite3.connect(database) as connection:
                version = connection.execute("PRAGMA user_version").fetchone()[0]
                assert version == 59, version
        finally:
            del os.environ["REDDINGTON_AUTH_FILE"]

        # Without sign-in there are no members to manage.
        with launch(binary, Path(tmp) / "open.sqlite") as base:
            off, _ = call(base, "/api/access/members/reload", method="POST", payload={}, status=400)
            assert "sign-in is off" in off["message"], off
    print(json.dumps({"studio_phase47_members": "passed"}))


if __name__ == "__main__":
    sys.exit(main())
