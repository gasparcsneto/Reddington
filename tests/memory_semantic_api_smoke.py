"""Exercise private memory search through the authenticated loopback API."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
import json
import os
from pathlib import Path
import signal
import sqlite3
from tempfile import TemporaryDirectory
from time import monotonic, sleep
from unittest.mock import patch
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from identity_smoke import auth_file, call, signin
from mcp_workflow_cancel_smoke import descendants
from server_harness import launch, test_binary

ROUTE = "/api/memory-semantic-search/"
OPTIONS = ("REDDINGTON_MEMORY_EMBEDDING_ARCHIVE", "REDDINGTON_MEMORY_EMBEDDING_GGUF",
           "REDDINGTON_MEMORY_EMBEDDING_PROFILES")
QUERY = {"query": "crédito para pegar o ônibus", "limit": 1}
MARKER = "private synthetic note marker"


def exchange(base, token, payload, profile="alpha", content_type="application/json"):
    headers = {"Content-Type": content_type}
    if token:
        headers["Authorization"] = f"Bearer {token}"
    body = payload if isinstance(payload, bytes) else json.dumps(payload).encode()
    request = Request(base + ROUTE + profile, data=body, headers=headers, method="POST")
    try:
        response = urlopen(request, timeout=10)
    except HTTPError as error:
        response = error
    with response:
        assert response.headers["Cache-Control"] == "no-store"
        encoded = response.read()
        assert MARKER.encode() not in encoded
        assert QUERY["query"].encode() not in encoded
        return response.status, json.loads(encoded)


def expect(base, token, payload, status, profile="alpha", content_type="application/json"):
    actual, body = exchange(base, token, payload, profile, content_type)
    assert actual == status, (actual, status, body)
    return body


def validate_disabled(base, tokens):
    alpha = signin(base, "alpha", tokens["alpha"])
    beta = signin(base, "beta", tokens["beta"])
    operator = signin(base, "operator", tokens["operator"])
    assert expect(base, alpha, QUERY, 503)["error"] == "semantic_unavailable"
    expect(base, beta, {"query": None}, 403)
    expect(base, operator, {"query": None}, 403)
    expect(base, None, QUERY, 401)
    body = json.dumps({"query": MARKER}).encode()
    assert expect(base, alpha, body.ljust(4096), 503)["error"] == "semantic_unavailable"
    assert expect(base, alpha, body.ljust(4097), 413)["error"] == "invalid_search_request"
    assert expect(base, alpha, body, 415, content_type="text/plain")["error"] == "invalid_search_request"
    assert expect(base, alpha, b'{"query":"' + MARKER.encode(), 400)["error"] == "invalid_search_request"
    for invalid in ({}, {"query": False}, {"query": MARKER, "limit": None},
                    {"query": MARKER, "limit": 1.0}, {"query": MARKER, "model": MARKER},
                    {"query": MARKER, "after": "note"}):
        assert expect(base, alpha, invalid, 422)["error"] == "invalid_search_request"
    expect(base, alpha, b'{"query":"first","query":"second"}', 422)
    for invalid in ({"query": MARKER + "\0"}, {"query": " \n\t"}, {"query": "é" * 129},
                    {"query": MARKER, "limit": -1}, {"query": MARKER, "limit": 17}):
        assert expect(base, alpha, invalid, 400)["error"] == "invalid_input"
    expect(base, alpha, {"query": "é" * 128, "limit": 16}, 503)
    call(base, "/api/session", token=alpha, method="DELETE")
    expect(base, alpha, QUERY, 401)


def read_state(database, sql, parameters=()):
    with closing(sqlite3.connect(database, timeout=3)) as db:
        return db.execute(sql, parameters).fetchall()


def until(check, seconds=8):
    deadline = monotonic() + seconds
    while monotonic() < deadline:
        if result := check():
            return result
        sleep(.015)
    raise AssertionError("local condition did not become ready")


def capsule(server):
    """Open a pidfd only for a Bubblewrap child of our test server."""
    for pid in descendants(server):
        try:
            directory = Path(f"/proc/{pid}")
            parent = int((directory / "stat").read_text().rsplit(")", 1)[1].split()[1])
            if parent == server and (directory / "comm").read_text().strip() == "bwrap":
                return os.pidfd_open(pid), pid
        except (FileNotFoundError, ProcessLookupError):
            continue
    return None


def await_capsule_exit(pid):
    until(lambda: not Path(f"/proc/{pid}").exists(), 3)


def verify_live_session_and_budget(base, server, tokens, alpha):
    with ThreadPoolExecutor(max_workers=1) as threads:
        work = threads.submit(exchange, base, alpha, QUERY)
        fd, pid = until(lambda: capsule(server), 3)
        try:
            signal.pidfd_send_signal(fd, signal.SIGSTOP)
            assert expect(base, alpha, QUERY, 429)["error"] == "semantic_busy"
            assert work.result(timeout=10)[0] == 504
        finally:
            try:
                signal.pidfd_send_signal(fd, signal.SIGCONT)
            except ProcessLookupError:
                pass
            os.close(fd)
        await_capsule_exit(pid)
        assert expect(base, alpha, QUERY, 200)["items"][0]["key"] == "transit"

        work = threads.submit(exchange, base, alpha, QUERY)
        fd, pid = until(lambda: capsule(server), 3)
        os.close(fd)
        call(base, "/api/session", token=alpha, method="DELETE")
        status, response = work.result(timeout=8)
        assert status == 401 and "items" not in response
        await_capsule_exit(pid)

        alpha = signin(base, "alpha", tokens["alpha"])
        work = threads.submit(exchange, base, alpha, QUERY)
        fd, pid = until(lambda: capsule(server), 3)
        os.close(fd)
        replacement = signin(base, "alpha", tokens["alpha"])
        status, response = work.result(timeout=8)
        assert status == 401 and "items" not in response
        await_capsule_exit(pid)
        assert expect(base, replacement, QUERY, 200)["items"][0]["key"] == "transit"
        return replacement


def validate_real(base, server, database, tokens):
    alpha = signin(base, "alpha", tokens["alpha"])
    beta = signin(base, "beta", tokens["beta"])
    operator = signin(base, "operator", tokens["operator"])
    note = call(base, "/api/memory/alpha/transit", token=alpha, method="PUT",
                payload={"value": "recarregar o bilhete de transporte coletivo " + MARKER})
    call(base, "/api/memory/beta/foreign", token=beta, method="PUT",
         payload={"value": QUERY["query"]})
    until(lambda: read_state(database, "SELECT 1 FROM memory_embedding_jobs WHERE embedding IS NOT NULL"))
    assert expect(base, alpha, QUERY, 200) == {
        "index_state": "ready", "items": [{"key": "transit", "updated_ms": note["updated_ms"]}],
    }
    expect(base, beta, QUERY, 403)
    expect(base, beta, QUERY, 503, profile="beta")
    expect(base, operator, QUERY, 403)
    call(base, "/api/memory/alpha/dense", token=alpha, method="PUT", payload={"value": " a" * 2048})
    until(lambda: read_state(database, "SELECT 1 FROM memory_embedding_jobs WHERE key='dense' AND terminal=1"))
    assert expect(base, alpha, QUERY, 200)["index_state"] == "indexing"
    assert read_state(database, "SELECT DISTINCT profile FROM memory_embedding_jobs") == [("alpha",)]
    alpha = verify_live_session_and_budget(base, server, tokens, alpha)
    with ThreadPoolExecutor(max_workers=1) as executor:
        pending = executor.submit(exchange, base, alpha, QUERY)
        fd, _ = until(lambda: capsule(server), 3)
        os.close(fd)
        # Simulate an operator generation change after request admission.
        with closing(sqlite3.connect(database, timeout=3)) as db, db:
            db.execute("UPDATE memory_embedding_models SET generation=lower(hex(randomblob(16))) WHERE profile='alpha'")
        status, result = pending.result(timeout=8)
        assert status == 409 and result["error"] == "semantic_index_changed"
        assert "items" not in result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--real", action="store_true", help="run the pinned local model and process tests")
    args = parser.parse_args()
    with TemporaryDirectory(prefix="reddington-semantic-search-api-") as directory, patch.dict(os.environ):
        root = Path(directory)
        database = root / "ledger.sqlite"
        authority = root / "authority.json"
        tokens = auth_file(authority)
        for option in OPTIONS:
            os.environ.pop(option, None)
        os.environ["REDDINGTON_AUTH_FILE"] = str(authority)
        if args.real:
            os.environ.update(zip(OPTIONS, (os.environ["REDDINGTON_TEST_LLAMA_ARCHIVE"],
                                            os.environ["REDDINGTON_TEST_EMBEDDING_GGUF"], "alpha")))
            with launch(test_binary(), database, worker_mode="external", include_pid=True) as (base, server):
                validate_real(base, server, database, tokens)
            for option in OPTIONS:
                os.environ.pop(option)
            with launch(test_binary(), database, worker_mode="external") as base:
                alpha = signin(base, "alpha", tokens["alpha"])
                expect(base, alpha, QUERY, 503)
                assert read_state(database, "SELECT count(*) FROM memory_embedding_jobs") == [(0,)]
                assert MARKER in call(base, "/api/memory/alpha/transit", token=alpha)["value"]
        else:
            with launch(test_binary(), database, worker_mode="external") as base:
                validate_disabled(base, tokens)
            os.environ.pop("REDDINGTON_AUTH_FILE")
            with launch(test_binary(), root / "legacy.sqlite", worker_mode="external") as base:
                expect(base, None, {"query": None}, 403)
    checks = (["ready", "indexing", "opt_in", "429_busy", "504_timeout", "logout_in_flight",
               "login_replacement_in_flight", "slot_recovery", "generation_changed_409",
               "metadata_only", "disable_reconciled"]
              if args.real else ["cross_profile_403", "operator_403", "legacy_403", "login_401",
                                 "disabled_503", "strict_body", "bounded_bytes", "no_store"])
    print(json.dumps({"semantic_api": "passed", "real_local_model": args.real, "checks": checks}))


if __name__ == "__main__":
    main()
