"""Verify profile memory search over real authenticated HTTP on loopback."""

from contextlib import closing
import json
import os
from pathlib import Path
import sqlite3
from tempfile import TemporaryDirectory
from time import time_ns
from unittest.mock import patch
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from identity_smoke import auth_file, call, signin
from server_harness import launch, test_binary


PATH = "/api/memory-search/alpha"
NOTE = "/api/memory/alpha/search"
TERM = "café %_'"
MARKER = "synthetic input retained only in the request"


def search(base, token, payload, status=200, path=PATH):
    return call(base, path, token=token, method="POST", payload=payload, status=status)


def raw_search(base, token, body, expected, content_type="application/json"):
    headers = {"Authorization": f"Bearer {token}"}
    if content_type:
        headers["Content-Type"] = content_type
    request = Request(base + PATH, data=body, method="POST", headers=headers)
    try:
        response = urlopen(request, timeout=5)
    except HTTPError as error:
        response = error
    with response:
        assert response.status == expected, (response.status, expected)
        assert response.headers["Cache-Control"] == "no-store"
        output = response.read()
        assert MARKER.encode() not in output
        return json.loads(output)


def verify_validation(base, alpha):
    decode_error = {"error": "invalid_search_request", "message": "Invalid memory search request"}
    valid = json.dumps({"query": "none"}).encode()
    assert raw_search(base, alpha, valid.ljust(4096), 200) == {"items": [], "next_after": None}
    assert raw_search(base, alpha, valid.ljust(4097), 413) == decode_error
    assert raw_search(base, alpha, valid, 415, content_type="text/plain") == decode_error
    invalid_syntax = b'{"query":"' + MARKER.encode() + b'"'
    assert raw_search(base, alpha, invalid_syntax, 400) == decode_error
    for wrong_shape in ({}, {"query": None}, {"query": 1}, {"query": "none", "limit": None},
                        {"query": "none", "after": None}, {"query": "none", "limit": True},
                        {"query": "none", "limit": 1.5}, {"query": "none", MARKER: "redacted"}):
        assert search(base, alpha, wrong_shape, status=422) == decode_error
    assert raw_search(base, alpha, b'{"query":"one","query":"two"}', 422) == decode_error
    for wrong_value in ({"query": " \t\n"}, {"query": MARKER + "\0"}, {"query": "é" * 129},
                        {"query": MARKER, "limit": -1}, {"query": "none", "limit": 0},
                        {"query": "none", "limit": 17}, {"query": "none", "after": ""},
                        {"query": "none", "after": MARKER}):
        rejected = search(base, alpha, wrong_value, status=400)
        assert rejected["error"] == "invalid_input" and MARKER not in rejected["message"]
    assert search(base, alpha, {"query": "é" * 128}) == {"items": [], "next_after": None}


def authenticated(base, database, tokens):
    alpha = signin(base, "alpha", tokens["alpha"])
    beta = signin(base, "beta", tokens["beta"])
    operator = signin(base, "operator", tokens["operator"])
    original = call(base, NOTE, token=alpha, method="PUT", payload={"value": TERM + " original"})
    timed = call(base, "/api/memory/alpha/A-first", token=alpha, method="PUT", payload={
        "value": TERM + " timed",
        "retention": {"mode": "until", "expires_ms": time_ns() // 1_000_000 + 120_000},
    })
    neighbor = call(base, "/api/memory/beta/neighbor", token=beta, method="PUT", payload={"value": TERM})
    with closing(sqlite3.connect(database, timeout=3)) as db, db:
        db.execute("INSERT INTO profile_memory VALUES(?,?,?,?,?)", ("alpha", "expired", TERM, 1, 2))

    query = {"query": TERM, "limit": 1}
    first = search(base, alpha, query)
    assert first == {"items": [{field: timed[field] for field in ("key", "updated_ms", "expires_ms")}],
                     "next_after": "A-first"}
    second = search(base, alpha, query | {"after": first["next_after"]})
    assert second == {"items": [{"key": "search", "updated_ms": original["updated_ms"]}], "next_after": None}
    assert call(base, NOTE, token=alpha) == original
    call(base, "/api/memory/alpha/expired", token=alpha, status=404)
    with closing(sqlite3.connect(database, timeout=3)) as db:
        assert db.execute("SELECT expires_ms FROM profile_memory WHERE profile='alpha' AND key='expired'").fetchone() == (2,)

    search(base, beta, query, status=403)
    search(base, beta, {"query": None, MARKER: 1}, status=403)
    search(base, None, query, status=401)
    assert search(base, operator, query, path="/api/memory-search/beta") == {
        "items": [{"key": "neighbor", "updated_ms": neighbor["updated_ms"]}], "next_after": None,
    }
    assert search(base, operator, query, path="/api/memory-search/missing") == {"items": [], "next_after": None}
    search(base, operator, query, status=400, path="/api/memory-search/invalid%20id")
    verify_validation(base, alpha)

    for index in range(11):
        call(base, f"/api/memory/alpha/page{index:02}", token=alpha, method="PUT", payload={"value": "default page"})
    default_page = search(base, alpha, {"query": "default page"})
    assert len(default_page["items"]) == 10 and default_page["next_after"] == "page09"

    replacement = signin(base, "alpha", tokens["alpha"])
    search(base, alpha, query, status=401)
    assert search(base, replacement, query) == first
    assert call(base, "/api/session", token=replacement, method="DELETE") == {"signed_out": True}
    search(base, replacement, query, status=401)


def main():
    with TemporaryDirectory(prefix="reddington-memory-search-api-") as directory:
        root = Path(directory)
        database = root / "ledger.sqlite"
        authority = root / "authority.json"
        tokens = auth_file(authority)
        with patch.dict(os.environ, {"REDDINGTON_AUTH_FILE": str(authority)}):
            with launch(test_binary(), database, worker_mode="external") as base:
                authenticated(base, database, tokens)
        with patch.dict(os.environ):
            os.environ.pop("REDDINGTON_AUTH_FILE", None)
            with launch(test_binary(), root / "legacy.sqlite", worker_mode="external") as base:
                call(base, NOTE, method="PUT", payload={"value": TERM})
                assert call(base, NOTE)["value"] == TERM
                search(base, None, {"query": TERM}, status=403)
                search(base, None, {"query": None}, status=403)
    print(json.dumps({
        "synthetic_inputs": True,
        "worker_mode": "external",
        "authorized_roles": ["own_profile", "operator_with_explicit_profile"],
        "authorization_status": {"unauthenticated": 401, "foreign_profile": 403, "replaced_login": 401,
                                 "logged_out": 401, "legacy_mode": 403},
        "request_status": {"body_4096_bytes": 200, "body_4097_bytes": 413, "invalid_content_type": 415,
                           "invalid_syntax": 400, "invalid_shape": 422, "invalid_value": 400},
        "checks": ["metadata_only", "literal_unicode", "stable_cursor", "default_limit_ten",
                   "expired_row_hidden_before_collection", "key_search_compatible", "sanitized_errors_no_store"],
    }, indent=2))


if __name__ == "__main__":
    main()
