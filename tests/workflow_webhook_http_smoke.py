"""Local acceptance for a provisioned, authenticated pure workflow webhook."""

from base64 import urlsafe_b64decode
from contextlib import ExitStack, contextmanager
from http.client import HTTPResponse
import json
import os
from pathlib import Path
import re
import socket
import subprocess
from tempfile import TemporaryDirectory
from time import monotonic
from unittest.mock import patch
from urllib.error import HTTPError
from urllib.parse import urlsplit
from urllib.request import Request, urlopen

from identity_smoke import auth_file, call, signin
from server_harness import launch, test_binary
from workflow_schedule_api_smoke import wait_run
from workflow_schedule_runtime_smoke import workflow

OPT_IN = "REDDINGTON_WORKFLOW_WEBHOOKS"
ADMIN = "/api/workflow-webhooks"
DELIVERY = "/api/webhooks/local/v1/entry"
ENTRY = ADMIN + "/entry"
EVENT = b'{"value":17}'
DRAFT = {"endpoint": "entry", "workflow_id": "scheduled", "publication": 1}


def delivery(base, token, key="event", event=EVENT, *, status=202, path=DELIVERY, method="POST"):
    headers = {"Authorization": f"Bearer {token}", "Content-Type": "application/json", "Idempotency-Key": key}
    try:
        response = urlopen(Request(base + path, event, method=method, headers=headers), timeout=8)
    except HTTPError as error:
        response = error
    with response:
        assert response.status == status, (response.status, status)
        assert response.headers["Cache-Control"] == "no-store"
        data = response.read()
        assert token.encode() not in data
    return json.loads(data) if data else None


def command(base, operator, expected, action, status=200):
    return call(base, ENTRY + "/commands", token=operator, method="POST", status=status,
                payload={"expected_generation": expected, "command": action})


@contextmanager
def raw_request(base, token, key, *, extra=(), framing=("Content-Length: 12",), expect_continue=False):
    address = urlsplit(base)
    with socket.create_connection((address.hostname, address.port), timeout=8) as client:
        lines = [f"POST {DELIVERY} HTTP/1.1", f"Host: {address.netloc}", "Content-Type: application/json",
                 f"Authorization: Bearer {token}", f"Idempotency-Key: {key}", *framing, *extra]
        if expect_continue:
            lines.append("Expect: 100-continue")
        client.sendall(("\r\n".join(lines) + "\r\n\r\n").encode("ascii"))
        if expect_continue:
            # Hyper sends the interim response when the handler first polls the body.
            with client.makefile("rb", buffering=0) as stream:
                assert stream.readline() == b"HTTP/1.1 100 Continue\r\n"
                assert stream.readline() == b"\r\n"
        yield client


def read_response(client, status, code):
    with HTTPResponse(client) as response:
        response.begin()
        assert response.status == status, (response.status, status)
        assert response.headers["Cache-Control"] == "no-store"
        assert json.loads(response.read()) == {"error": code}


def verify_limits(base, token, operator):
    with raw_request(base, token, "big", framing=("Content-Length: 61441",)) as client:
        read_response(client, 413, "webhook_body_limit")
    with raw_request(base, token, "chunked", framing=("Transfer-Encoding: chunked",), expect_continue=True) as client:
        oversized = b"{}" + b" " * (60 * 1024 - 1)
        client.sendall(f"{len(oversized):x}\r\n".encode() + oversized + b"\r\n0\r\n\r\n")
        read_response(client, 413, "webhook_body_limit")
    with raw_request(base, token, "duplicate", extra=("Idempotency-Key: another",)) as client:
        read_response(client, 400, "invalid_webhook_request")
    with raw_request(base, token, "duplicate", extra=(f"Authorization: Bearer {token}",)) as client:
        read_response(client, 401, "webhook_unauthenticated")
    with raw_request(base, token, "forwarded", extra=("X-Forwarded-For: 127.0.0.1",)) as client:
        read_response(client, 400, "invalid_webhook_request")
    with raw_request(base, token, "wrong-origin", extra=("Origin: https://example.invalid",)) as client:
        with HTTPResponse(client) as response:
            response.begin()
            assert response.status == 403
    with raw_request(base, token, "encoded", extra=("Content-Encoding: gzip",)) as client:
        read_response(client, 415, "webhook_media_type")
    with raw_request(base, "invalid", "no-read") as client:
        read_response(client, 401, "webhook_unauthenticated")

    with raw_request(base, token, "timeout", expect_continue=True) as client:
        started = monotonic()
        read_response(client, 408, "webhook_body_timeout")
        assert 3.5 <= monotonic() - started < 8
    assert not delivery(base, token, "timeout")["reused"]

    # Eight local requests pause after headers. The ninth receives a fixed response without sending a body.
    with ExitStack() as sockets:
        pending = [sockets.enter_context(raw_request(base, token, f"held-{index}",
                   framing=(f"Content-Length: {len(EVENT)}",), expect_continue=True)) for index in range(8)]
        with raw_request(base, token, "too-many") as extra:
            read_response(extra, 429, "webhook_capacity")
        assert command(base, operator, 3, "revoke")["webhook"]["state"] == "revoked"
        for client in pending:
            client.sendall(EVENT)
        for client in pending:
            read_response(client, 401, "webhook_unauthenticated")
    delivery(base, token, status=401)


def assert_bad_start(binary, database, env, message):
    outcome = subprocess.run([str(binary)], env=os.environ | env | {"REDDINGTON_DB": str(database)},
                             capture_output=True, text=True, timeout=8)
    assert outcome.returncode != 0 and message in outcome.stderr


def main():
    with TemporaryDirectory(prefix="reddington-webhook-http-") as directory, patch.dict(os.environ):
        path = Path(directory)
        binary = test_binary()
        database, authority = path / "workflow.sqlite", path / "auth.json"
        accounts = auth_file(authority)
        for key in (OPT_IN, "REDDINGTON_ROUTINE_PROFILES", "REDDINGTON_WORKFLOW_SCHEDULER", "REDDINGTON_AUTH_FILE"):
            os.environ.pop(key, None)
        assert_bad_start(binary, database, {OPT_IN: "local"}, "workflow webhooks require operator authentication")
        assert_bad_start(binary, database, {OPT_IN: "unexpected"}, "REDDINGTON_WORKFLOW_WEBHOOKS must be off or local")
        assert_bad_start(binary, database, {OPT_IN: "local", "REDDINGTON_ADDR": "0.0.0.0:0"},
                         "the local editor requires a loopback address")
        os.environ["REDDINGTON_AUTH_FILE"] = str(authority)
        with launch(binary, database) as base:
            operator = signin(base, "operator", accounts["operator"])
            assert call(base, "/api/workflow-webhook-mode", token=operator) == {"enabled": False}
            delivery(base, "disabled", status=404)
            call(base, ADMIN, token=operator, method="POST", payload=DRAFT, status=404)

        os.environ[OPT_IN] = "local"
        log_path = path / "server.log"
        with log_path.open("w") as log, launch(binary, database, worker_mode="external", stderr=log) as base:
            operator = signin(base, "operator", accounts["operator"])
            profile = signin(base, "alpha", accounts["alpha"])
            assert call(base, "/api/workflow-webhook-mode", token=operator) == {"enabled": True}
            call(base, "/api/workflow-webhook-mode", token=profile, status=403)
            call(base, ADMIN, token=profile, status=403)
            call(base, ADMIN, method="POST", payload=DRAFT, status=401)
            call(base, ADMIN, token=profile, method="POST", payload=DRAFT, status=403)
            for number, value in ((1, 11), (2, 22)):
                publication = {"workflow": workflow(value)}
                if number == 2:
                    publication["expected_revision"] = 1
                call(base, "/api/workflows", token=operator, method="POST", payload=publication, status=201)
            draft = call(base, ADMIN, token=operator, method="POST", payload=DRAFT, status=201)
            initial = draft["credential"]
            assert re.fullmatch(r"[A-Za-z0-9_-]{43}", initial) and len(urlsafe_b64decode(initial + "=")) == 32
            assert draft["webhook"]["state"] == "paused" and draft["webhook"]["generation"] == 1
            assert call(base, ADMIN + "?limit=1", token=operator) == {
                "items": [draft["webhook"]], "next_after": None,
            }
            assert call(base, ADMIN + "?after=entry&limit=1", token=operator) == {
                "items": [], "next_after": None,
            }
            delivery(base, initial, status=401)
            assert "credential" not in call(base, ENTRY, token=operator)
            assert command(base, operator, 1, "enable")["webhook"]["state"] == "enabled"
            delivery(base, initial, status=400, path=DELIVERY + "?ignored=true")
            delivery(base, initial, status=405, method="PUT")
            delivery(base, initial, status=400, event=json.dumps({"echo": initial}).encode())
            accepted = delivery(base, initial)
            assert accepted["revision"] == 1 and not accepted["reused"]
            assert delivery(base, initial, status=200)["run_id"] == accepted["run_id"]
            assert delivery(base, initial, event=b'{"value": 17}', status=409)["error"] == "webhook_idempotency_conflict"
            call(base, f"/api/runs/{accepted['run_id']}", token=initial, status=401)
            limits = call(base, "/api/status", token=operator)
            manual = [call(base, "/api/runs", token=operator, method="POST", status=202,
                           payload={"workflow_id": "scheduled"})["run_id"] for _ in range(limits["capacity"] - 1)]
            assert delivery(base, initial, "retry", status=429)["error"] == "workflow_capacity"
            assert delivery(base, initial, status=200)["run_id"] == accepted["run_id"]
            call(base, f"/api/runs/{manual[0]}/cancel", token=operator, method="POST")
            assert not delivery(base, initial, "retry")["reused"]
            with launch(binary, database, ("worker",)):
                run = wait_run(base, operator, accepted["run_id"])
                assert run["revision"] == 1 and run["output"]["result"]["value"] == 11
                assert run["input"] == {"trigger": {"kind": "webhook", "endpoint": "entry"}, "event": {"value": 17}}
                # Complete the ordinary backlog before testing the inlet's separate concurrency bound.
                wait_run(base, operator, manual[-1])
            assert call(base, "/api/status", token=operator)["queued"] <= 1
            rotated = command(base, operator, 2, "rotate")
            credential = rotated["credential"]
            assert credential != initial and rotated["webhook"]["generation"] == 3
            delivery(base, initial, status=401)
            assert delivery(base, credential, status=200)["run_id"] == accepted["run_id"]

        with log_path.open("a") as log, launch(binary, database, worker_mode="external", stderr=log) as base:
            operator = signin(base, "operator", accounts["operator"])
            assert delivery(base, credential, status=200)["run_id"] == accepted["run_id"]
            before = call(base, "/api/status", token=operator)["queued"]
            verify_limits(base, credential, operator)
            assert call(base, "/api/status", token=operator)["queued"] == before + 1
            entry = call(base, ENTRY, token=operator)
            assert "credential" not in entry and not entry["webhook"]["credential_configured"]
        for saved in (log_path.read_bytes(), database.read_bytes()):
            assert all(secret.encode() not in saved for secret in (initial, credential))
    print(json.dumps({"workflow_webhook_http": "passed", "checks": [
        "loopback_and_opt_in", "operator_provisioning", "dedicated_credential_rotation", "pinned_pure_run",
        "receipt_reuse_after_restart", "body_and_header_limits_before_read", "streamed_body_limit_and_timeout",
        "shared_queue_backpressure", "inlet_concurrency_limit", "revocation_during_read", "sanitized_responses_and_store",
        "operator_mode_and_metadata_catalog",
    ]}))


if __name__ == "__main__":
    main()
