"""Qualify live API sharing with synthetic identities and an isolated local server."""

from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import secrets
from tempfile import TemporaryDirectory
from threading import Barrier
from time import sleep, time_ns
from unittest.mock import patch
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from identity_smoke import call, signin
from server_harness import launch, test_binary


ROUTE = "/api/memory-shares"
PRIVATE = "/api/memory/alpha/private-key"
MARKER = "synthetic private memory body"


def now_ms():
    return time_ns() // 1_000_000


def configure(path):
    profiles = {"operator": None, "source": "alpha", "recipient": "beta", "peer": "beta", "ordinary": "gamma"}
    tokens = {name: secrets.token_hex(32) for name in profiles}
    records = []
    for name, profile in profiles.items():
        record = {"id": name, "role": "profile" if profile else "operator", "profile": profile,
                  "token_sha256": hashlib.sha256(tokens[name].encode()).hexdigest()}
        if name in {"source", "recipient", "peer"}:
            record["memory_affiliation"] = f"{name}-initial"
        records.append(record)
    path.touch(mode=0o600)
    path.write_text(json.dumps(records))
    return tokens


def login(base, tokens, name):
    result = call(base, "/api/session", method="POST", payload={"id": name, "token": tokens[name]})
    assert "memory_affiliation" not in result["principal"]
    return result["token"]


def issue(base, owner, revision, request_key, *, deadline=None, status=200, **changes):
    body = {"key": "private-key", "revision": revision, "recipient": "recipient", "recipient_profile": "beta",
            "usage": "read", "expires_ms": deadline if deadline is not None else now_ms() + 120_000,
            "request_key": request_key}
    return call(base, ROUTE, token=owner, method="POST", status=status, payload=body | changes)


def concurrent_revoke(base, owner, recipient, path):
    barrier = Barrier(2, timeout=5)

    def read():
        barrier.wait()
        request = Request(base + path, headers={"Authorization": f"Bearer {recipient}"})
        try:
            response = urlopen(request, timeout=5)
        except HTTPError as error:
            response = error
        with response:
            assert response.headers["Cache-Control"] == "no-store"
            payload = json.loads(response.read())
            if response.status == 200:
                assert payload["value"] == MARKER
            else:
                assert response.status == 404 and payload["error"] == "not_found"

    with ThreadPoolExecutor(1) as pool:
        event = pool.submit(read)
        barrier.wait()
        call(base, path, token=owner, method="DELETE", status=204)
        event.result(timeout=10)
    return call(base, path, token=recipient, status=404)


def authenticated(base, tokens):
    owner, recipient, peer, operator, ordinary = (login(base, tokens, name)
        for name in ("source", "recipient", "peer", "operator", "ordinary"))
    call(base, PRIVATE, token=owner, method="PUT", payload={"value": MARKER})
    source = call(base, ROUTE + "/source/private-key", token=owner)
    revision = source["revision"]
    assert source["note"]["key"] == "private-key" and MARKER not in json.dumps(source)
    call(base, ROUTE + "/source/private-key", token=recipient, status=404)
    call(base, PRIVATE, token=recipient, status=403)
    call(base, ROUTE, status=401)
    call(base, ROUTE, token=ordinary, status=403)
    call(base, ROUTE, token=operator, status=403)
    for denied in (ordinary, operator):
        call(base, ROUTE, token=denied, method="POST", payload={MARKER: None}, status=403)
    issue(base, operator, revision, "operator", status=403)
    issue(base, owner, revision, "wrong-profile", recipient_profile="gamma", status=404)
    issue(base, owner, revision, "no-affiliation", recipient="ordinary", recipient_profile="gamma", status=404)
    rejected = issue(base, owner, revision, "forged", status=422, **{MARKER: "invalid"})
    assert MARKER not in json.dumps(rejected)

    deadline = now_ms() + 120_000
    grant = issue(base, owner, revision, "first", deadline=deadline)
    assert issue(base, owner, revision, "first", deadline=deadline) == grant
    issue(base, owner, revision, "first", deadline=deadline, usage="read_and_local_turn", status=409)
    assert grant["recipient"] == "recipient" and grant["recipient_profile"] == "beta"
    descriptor = grant["share"]
    path = ROUTE + "/" + descriptor["id"]
    assert call(base, ROUTE, token=recipient) == {"items": [descriptor], "next_after": None}
    assert call(base, ROUTE + "/outgoing", token=owner) == {"items": [grant], "next_after": None}
    assert call(base, ROUTE + "?after=" + descriptor["id"], token=recipient)["items"] == []
    assert call(base, ROUTE, token=peer)["items"] == []
    assert call(base, path, token=recipient) == {"share": descriptor, "value": MARKER}
    unknown = call(base, ROUTE + "/" + "0" * 32, token=recipient, status=404)
    assert call(base, path, token=peer, status=404) == unknown
    assert call(base, path, token=recipient, method="DELETE", status=404) == unknown
    call(base, path, token=operator, status=403)
    call(base, ROUTE + "/audit", token=owner, status=403)
    assert concurrent_revoke(base, owner, recipient, path) == unknown
    call(base, path, token=owner, method="DELETE", status=204)
    issue(base, owner, revision, "first", deadline=deadline, status=409)
    audit = call(base, ROUTE + "/audit", token=operator)
    assert [event["operation"] for event in audit] == ["issued", "revoked"]
    for event in audit:
        assert set(event) == {"id", "actor", "owner", "operation", "share_id", "timestamp_ms"}
        assert event["actor"] == "source" and event["share_id"] == descriptor["id"]
    assert all(item not in json.dumps(audit) for item in (MARKER, "private-key", "recipient-initial"))
    assert call(base, ROUTE + f"/audit?after={audit[0]['id']}", token=operator) == audit[1:]

    expires = now_ms() + 2_000
    expiring = issue(base, owner, revision, "expires", deadline=expires)["share"]
    sleep(max(0, (expires - now_ms()) / 1_000) + .015)
    assert call(base, ROUTE + "/" + expiring["id"], token=recipient, status=404) == unknown
    surviving = issue(base, owner, revision, "rotation")["share"]
    surviving_path = ROUTE + "/" + surviving["id"]
    assert call(base, surviving_path, token=recipient)["value"] == MARKER
    replacement = login(base, tokens, "recipient")
    call(base, surviving_path, token=recipient, status=401)
    assert call(base, surviving_path, token=replacement)["value"] == MARKER
    call(base, "/api/session", token=replacement, method="DELETE")
    call(base, surviving_path, token=replacement, status=401)
    return surviving_path


def main():
    with TemporaryDirectory(prefix="reddington-share-api-") as directory:
        root = Path(directory)
        db = root / "local.sqlite"
        authority = root / "authority.json"
        tokens = configure(authority)
        with patch.dict(os.environ, {"REDDINGTON_AUTH_FILE": str(authority)}):
            with launch(test_binary(), db, worker_mode="external") as base:
                shared = authenticated(base, tokens)
            records = json.loads(authority.read_text())
            next(record for record in records if record["id"] == "recipient")["memory_affiliation"] = "recipient-new"
            authority.write_text(json.dumps(records))
            with launch(test_binary(), db, worker_mode="external") as base:
                token = signin(base, "recipient", tokens["recipient"])
                call(base, shared, token=token, status=404)
                assert call(base, ROUTE, token=token)["items"] == []
        with patch.dict(os.environ):
            os.environ.pop("REDDINGTON_AUTH_FILE", None)
            with launch(test_binary(), root / "legacy.sqlite", worker_mode="external") as base:
                call(base, ROUTE, status=403)
                call(base, ROUTE, method="POST", payload={MARKER: None}, status=403)
                call(base, PRIVATE, method="PUT", payload={"value": MARKER})
                assert call(base, PRIVATE)["value"] == MARKER
    print(json.dumps({"sharing_api": "passed", "synthetic_inputs": True, "worker_mode": "external",
                      "uniform_404": True, "session_replacement_and_logout": True,
                      "affiliation_changed_across_restart": True, "concurrent_revocation": True,
                      "audit_deduplicated_and_sanitized": True, "legacy": True}))


if __name__ == "__main__":
    main()
