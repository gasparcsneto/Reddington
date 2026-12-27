"""Verify approved pure delegation through the authenticated loopback API."""

import hashlib
import json
import os
from pathlib import Path
from queue import Empty
import secrets
import subprocess
from tempfile import TemporaryDirectory
from time import monotonic, sleep
from unittest.mock import patch
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from identity_smoke import auth_file, call, signin
from profile_inference_smoke import BRIDGE, observed, peer_server, submit
from server_harness import launch, test_binary

ROOT = "/api/agents/alpha/session/model-turns"
PARENT = ROOT + "/parent/delegations"
CATALOG = "/api/agents/alpha/delegation-tools"
MARKER = "synthetic private fixture"


def raw(base, path, token, payload, expected, content_type="application/json"):
    headers = {"Content-Type": content_type}
    if token:
        headers["Authorization"] = f"Bearer {token}"
    request = Request(base + path, data=payload, method="POST", headers=headers)
    try:
        response = urlopen(request, timeout=5)
    except HTTPError as error:
        response = error
    with response:
        assert response.status == expected, (path, response.status, expected)
        assert response.headers["Cache-Control"] == "no-store"
        body = response.read()
        assert MARKER.encode() not in body
        return json.loads(body)


def confirm_parent(base, alpha, key):
    with submit(base, alpha, key, MARKER) as response:
        records = [json.loads(line) for line in response]
    assert records[-1]["type"] == "finished"
    assert observed(base, alpha, key, "succeeded", route=ROOT)["state"] == "succeeded"


def confirmed(base, token, path, value):
    deadline = monotonic() + 4
    while monotonic() < deadline:
        receipt = call(base, path, token=token)
        if receipt["state"] == "succeeded":
            assert receipt["result"] == value and receipt["attempt"] == 1
            assert "argument" not in receipt
            return receipt
        assert receipt["state"] in ("queued", "running"), receipt
        sleep(.03)
    raise AssertionError("approved delegation did not complete")


def request(tool, descriptor, key, argument):
    return {"request_key": key, "tool": tool, "argument": argument,
            "manifest_sha256": descriptor["manifest_sha256"], "approved": True}


def test_http(base, tokens, requests, database):
    alpha = signin(base, "alpha", tokens["alpha"])
    colleague = signin(base, "colleague", tokens["colleague"])
    beta = signin(base, "beta", tokens["beta"])
    operator = signin(base, "operator", tokens["operator"])
    raw(base, PARENT, None, b"{}", 401)
    raw(base, PARENT, beta, b"{}", 403)
    raw(base, PARENT, operator, b"{}", 403)
    call(base, "/api/agents/beta/delegation-tools", token=beta, status=403)
    catalog = {entry["tool"]: entry for entry in call(base, CATALOG, token=alpha)}
    assert set(catalog) == {"math.sum", "text.uppercase"}
    assert all(entry["descriptor"]["effect"] == "pure" for entry in catalog.values())

    approved = request("math.sum", catalog["math.sum"], "sum", [2, 3, -1])
    post = lambda body, expected: raw(base, PARENT, alpha, json.dumps(body).encode(), expected)
    call(base, PARENT, token=alpha, status=404)
    post(approved, 404)
    confirm_parent(base, alpha, "parent")
    assert {entry["tool"]: entry for entry in call(base, PARENT, token=alpha)} == catalog
    call(base, PARENT, token=colleague, status=404)
    raw(base, PARENT, colleague, json.dumps(approved).encode(), 404)
    post(approved | {"approved": False}, 400)
    post(approved | {"manifest_sha256": "0" * 64}, 409)
    post(approved | {"tool": "shell", "argument": MARKER}, 422)
    post(approved | {"context": MARKER}, 422)
    raw(base, PARENT, alpha, b'{"argument":"' + MARKER.encode(), 400)
    raw(base, PARENT, alpha, json.dumps(approved).encode(), 415, "text/plain")
    raw(base, PARENT, alpha, json.dumps(approved).encode().ljust(16_385), 413)
    admitted = raw(base, PARENT, alpha, json.dumps(approved).encode().ljust(16_384), 202)
    path = f"{PARENT}/{admitted['id']}"
    assert admitted["state"] == "queued" and admitted["result"] is None
    value = confirmed(base, alpha, path, 4)
    duplicate = subprocess.run(
        [str(test_binary())], env=os.environ | {"REDDINGTON_ADDR": "127.0.0.1:0",
                                               "REDDINGTON_DB": str(database), "REDDINGTON_WORKER": "external"},
        capture_output=True, text=True, timeout=10, check=False,
    )
    # The Studio-wide authority lock now refuses duplicate HTTP owners before
    # the delegation-specific recovery can run. The active session stays intact.
    assert duplicate.returncode != 0 and "Studio server owns this database" in duplicate.stderr, duplicate.stderr
    assert call(base, path, token=alpha) == value
    assert post(approved, 200) == value
    post(approved | {"argument": [1]}, 409)
    call(base, path, token=colleague, status=404)
    call(base, path + "/events", token=colleague, status=404)
    raw(base, path + "/cancel", colleague, b"{}", 404)
    assert raw(base, path + "/cancel", alpha, b"{}", 200) == value
    events = call(base, path + "/events", token=alpha)
    assert [event["kind"] for event in events] == ["queued", "running", "succeeded"]
    assert all(set(event) == {"sequence", "kind", "attempt", "time_ms"} for event in events)

    upper = request("text.uppercase", catalog["text.uppercase"], "upper", "São Paulo")
    second = post(upper, 202)
    confirmed(base, alpha, f"{PARENT}/{second['id']}", "SÃO PAULO")
    post(upper | {"request_key": "third"}, 429)
    assert requests.get_nowait() == MARKER
    try:
        requests.get_nowait()
    except Empty:
        pass
    else:
        raise AssertionError("delegation reached the model fixture")

    replacement = signin(base, "alpha", tokens["alpha"])
    call(base, path, token=alpha, status=401)
    call(base, PARENT, token=replacement, status=404)
    call(base, path, token=replacement, status=404)
    raw(base, PARENT, replacement, json.dumps(approved).encode(), 404)


def main():
    with TemporaryDirectory(prefix="reddington-delegation-") as directory, patch.dict(os.environ):
        root = Path(directory)
        auth = root / "auth.json"
        tokens = auth_file(auth)
        tokens["colleague"] = secrets.token_hex(32)
        records = json.loads(auth.read_text())
        records.append({"id":"colleague", "role":"profile", "profile":"alpha",
                        "token_sha256":hashlib.sha256(tokens["colleague"].encode()).hexdigest()})
        auth.write_text(json.dumps(records))
        os.environ.pop("REDDINGTON_DELEGATION_PROFILES", None)
        os.environ["REDDINGTON_AUTH_FILE"] = str(auth)
        with launch(test_binary(), root / "disabled.sqlite", worker_mode="external") as base:
            alpha = signin(base, "alpha", tokens["alpha"])
            call(base, CATALOG, token=alpha, status=403)
        with peer_server() as (port, requests, _):
            os.environ.update({"REDDINGTON_LLAMA_PORT": str(port), "REDDINGTON_MODEL_BRIDGE": str(BRIDGE),
                               "REDDINGTON_MODEL_PROFILES":"alpha", "REDDINGTON_DELEGATION_PROFILES":"alpha"})
            database = root / "enabled.sqlite"
            with launch(test_binary(), database, worker_mode="external") as base:
                test_http(base, tokens, requests, database)
        for name in ("REDDINGTON_AUTH_FILE", "REDDINGTON_LLAMA_PORT", "REDDINGTON_MODEL_BRIDGE",
                     "REDDINGTON_MODEL_PROFILES", "REDDINGTON_DELEGATION_PROFILES"):
            os.environ.pop(name, None)
        with launch(test_binary(), root / "legacy.sqlite", worker_mode="external") as base:
            raw(base, PARENT, None, b"{}", 403)
    print(json.dumps({"delegation_api": "passed", "provider": "synthetic_loopback_parent",
                      "checks": ["closed_catalog", "origin_login", "own_profile", "bounded_body",
                                 "approved_only", "idempotency", "two_pure_results", "single_http_owner",
                                 "terminal_cancel", "sanitized_events", "parent_quota", "replaced_login"]}))


if __name__ == "__main__":
    main()
