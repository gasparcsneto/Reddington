"""Prove one-time loopback wait admission with local-only synthetic credentials."""

import argparse
from base64 import urlsafe_b64encode
from concurrent.futures import ThreadPoolExecutor
from hashlib import sha256
import json
import os
from pathlib import Path
import secrets
import sqlite3
import subprocess
from tempfile import TemporaryDirectory
import time
from urllib.error import HTTPError
from urllib.request import Request, urlopen
from unittest.mock import patch

from identity_smoke import auth_file, call, signin
from server_harness import launch, test_binary
from studio_phase226_signal_wait_smoke import signal_flow


def issue():
    raw = secrets.token_bytes(32)
    return urlsafe_b64encode(raw).decode().rstrip("="), sha256(raw).hexdigest()


def management(run):
    return f"/api/runs/{run}/waits/pause/webhook-grant"


def delivery(base, run, token, event=b'{"result":42}', *, status=None, origin=None):
    path = f"/api/webhooks/local/v1/waits/{run}/pause"
    headers = {"Authorization": f"Bearer {token}", "Content-Type": "application/json"}
    if origin:
        headers["Origin"] = origin
    request = Request(base + path, event, headers=headers, method="POST")
    try:
        response = urlopen(request, timeout=8)
    except HTTPError as error:
        response = error
    with response:
        if status is not None:
            assert response.status == status, (response.status, status)
        if not origin:
            assert response.headers.get("Cache-Control") == "no-store"
        assert token.encode() not in response.read()
        return response.status


def until(base, run, operator, state):
    limit = time.monotonic() + 8
    while time.monotonic() < limit:
        view = call(base, f"/api/runs/{run}", token=operator)
        if any(step["node_id"] == "pause" and step["state"] == state for step in view["steps"]):
            return view
        time.sleep(0.02)
    raise AssertionError((run, state, view["state"]))


def begin(base, operator, workflow_id="wait-webhook"):
    run = call(base, "/api/runs", token=operator, method="POST", status=202,
               payload={"workflow_id": workflow_id, "input": {}})["run_id"]
    until(base, run, operator, "sleeping")
    return run


def grant(base, run, operator, digest, *, workspace="default", ttl=60_000, status=201):
    return call(base, management(run), token=operator, method="PUT", status=status,
                payload={"workspace_id": workspace, "verifier": digest, "ttl_ms": ttl})


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--browser", action="store_true")
    args = parser.parse_args()
    with TemporaryDirectory() as folder, patch.dict(os.environ):
        root = Path(folder)
        database = root / "runs.sqlite"
        authority = root / "authority.json"
        accounts = auth_file(authority)
        os.environ["REDDINGTON_AUTH_FILE"] = str(authority)
        os.environ["REDDINGTON_WORKFLOW_WEBHOOKS"] = "off"
        binary = test_binary()
        with launch(binary, database) as base:
            operator = signin(base, "operator", accounts["operator"])
            grant(base, 1, operator, issue()[1], status=404)
            delivery(base, 1, issue()[0], status=404)
        os.environ["REDDINGTON_WORKFLOW_WEBHOOKS"] = "local"
        with launch(binary, database) as base:
            operator = signin(base, "operator", accounts["operator"])
            profile = signin(base, "alpha", accounts["alpha"])
            call(base, "/api/workflows", token=operator, method="POST", status=201,
                 payload={"workflow": signal_flow("wait-webhook")})
            held, other, expired, revoked, cancelled = [begin(base, operator) for _ in range(5)]
            call(base, "/api/workflows", token=operator, method="POST", status=201,
                 payload={"workflow": signal_flow("wait-webhook-moved")})
            moved = begin(base, operator, "wait-webhook-moved")
            token, digest = issue()
            expiry_token, expiry_digest = issue()
            revoked_token, revoked_digest = issue()
            replacement_token, replacement_digest = issue()
            cancel_token, cancel_digest = issue()
            moved_token, moved_digest = issue()
            grant(base, held, profile, digest, status=403)
            grant(base, held, operator, digest, workspace="another", status=409)
            granted = grant(base, held, operator, digest)
            assert list(granted) == ["expires_ms"], granted
            grant(base, held, operator, issue()[1], status=409)
            grant(base, other, operator, digest, status=409)
            grant(base, expired, operator, expiry_digest, ttl=1000)
            grant(base, revoked, operator, revoked_digest)
            grant(base, cancelled, operator, cancel_digest)
            grant(base, moved, operator, moved_digest)
            call(base, management(revoked), token=operator, method="DELETE", status=204,
                 payload={"workspace_id": "default"})
            grant(base, revoked, operator, revoked_digest, status=409)
            grant(base, revoked, operator, replacement_digest)
            call(base, f"/api/runs/{cancelled}/cancel", token=operator, method="POST", payload={})
            delivery(base, other, token, status=401)
            with sqlite3.connect(database) as db:
                # A grant from the first ownership interval stays revoked
                # after a transfer away and back.
                db.execute("UPDATE workflows SET workspace_id='another' WHERE id='wait-webhook-moved'")
                db.execute("UPDATE workflows SET workspace_id='default' WHERE id='wait-webhook-moved'")
            delivery(base, moved, moved_token, status=401)
            delivery(base, held, token, status=403, origin="https://external.invalid")
            delivery(base, held, token, json.dumps({"echo": token}).encode(), status=400)
            delivery(base, held, token, b'{"a":1,"a":2}', status=400)
            with sqlite3.connect(database) as db:
                db.execute(f"""
                    CREATE TRIGGER fixture_reject_resume BEFORE INSERT ON events
                    WHEN NEW.run_id={int(held)} AND NEW.kind='step.wait_resumed'
                    BEGIN SELECT RAISE(ABORT, 'fixture'); END
                """)
            delivery(base, held, token, status=500)
            until(base, held, operator, "sleeping")
            with sqlite3.connect(database) as db:
                db.execute("DROP TRIGGER fixture_reject_resume")
            if args.browser:
                session = call(base, "/api/chat/sessions", token=operator, method="POST", status=201,
                               payload={"title": "Wait webhook", "mode": "workflow", "workflow_id": "wait-webhook"})
                if "session" in session:
                    session = session["session"]
                assistant = call(base, f"/api/chat/sessions/{session['id']}/messages", token=operator, method="POST",
                                 payload={"content": "Wait for a local webhook."})["assistant"]
                script = Path(__file__).parent / "e2e" / "phase236_wait_webhook.cjs"
                env = {**os.environ, "REDDINGTON_PHASE236": json.dumps({
                    "base": base, "auth": accounts["operator"], "thread": session["id"], "assistant": assistant["id"],
                })}
                subprocess.run(["node", str(script)], env=env, check=True, timeout=100)
        backup = root / "backup.sqlite"
        subprocess.run([str(binary), "backup", str(backup)], check=True, capture_output=True,
                       env={**os.environ, "REDDINGTON_DB": str(database)}, timeout=20)
        with sqlite3.connect(backup) as db:
            assert db.execute("SELECT COUNT(*) FROM wait_webhook_grants").fetchone()[0] == 0
        with launch(binary, backup) as base:
            operator = signin(base, "operator", accounts["operator"])
            delivery(base, held, token, status=401)
            until(base, held, operator, "sleeping")
        with launch(binary, database) as base:
            operator = signin(base, "operator", accounts["operator"])
            # An expired grant stays unavailable after a restart, without a callback.
            time.sleep(1.05)
            delivery(base, expired, expiry_token, status=401)
            delivery(base, revoked, revoked_token, status=401)
            delivery(base, revoked, replacement_token, status=204)
            delivery(base, cancelled, cancel_token, status=401)
            with ThreadPoolExecutor(max_workers=2) as pool:
                outcomes = list(pool.map(lambda _: delivery(base, held, token), range(2)))
            assert sorted(outcomes) == [204, 401], outcomes
            view = until(base, held, operator, "succeeded")
            assert next(step["output"] for step in view["steps"] if step["node_id"] == "pause")["resumed"]["body"] == {"result": 42}
            delivery(base, held, token, status=401)
            until(base, other, operator, "sleeping")
        with sqlite3.connect(database) as db:
            stored = db.execute("SELECT HEX(verifier),state FROM wait_webhook_grants WHERE run_id=?", (held,)).fetchone()
            assert stored == (digest.upper(), "consumed")
            assert token.encode() not in database.read_bytes()
    print(json.dumps({"studio_phase236_wait_webhook": "passed", "browser": args.browser}))


if __name__ == "__main__":
    main()
