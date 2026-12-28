"""Phase 163: a published endpoint's request that is safe to send again.

A caller that got no answer (a timeout, a dropped connection) sends the
request again. With an `Idempotency-Key` header the second request is the
run the first one started; without one it is a second run, as before.
A real server; the workflows call no model.
"""
import http.client
import json
import os
import sqlite3
import sys
import threading
import time
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.parse import urlsplit

from server_harness import launch, test_binary
from studio_phase52_run_ceilings_smoke import call, chain, save

CHECKS = 0
AUTH_ENV = "P163_PUBLICATION_KEY"
AUTH_TOKEN = "p163-" + "caller-token"
KEY_HEADER = "Idempotency-Key"
REPLAYED = "Idempotent-Replayed"


def check(condition, detail=None):
    global CHECKS
    CHECKS += 1
    assert condition, detail


def post(base, path, payload, headers=None, raw_headers=()):
    """One POST. Returns (status, body, headers): the answer's headers are what this phase is about."""
    target = urlsplit(base)
    connection = http.client.HTTPConnection(target.hostname, target.port, timeout=40)
    try:
        body = json.dumps(payload).encode()
        connection.putrequest("POST", path)
        connection.putheader("Content-Type", "application/json")
        connection.putheader("Content-Length", str(len(body)))
        for name, value in (headers or {}).items():
            connection.putheader(name, value)
        for name, value in raw_headers:
            connection.putheader(name, value)
        connection.endheaders(body)
        response = connection.getresponse()
        data = response.read()
        try:
            parsed = json.loads(data) if data else None
        except json.JSONDecodeError:
            parsed = data.decode(errors="replace")
        return response.status, parsed, {name.lower(): value for name, value in response.getheaders()}
    finally:
        connection.close()


def run(base, slug, payload, key=None, status=200, **extra):
    headers = dict(extra)
    if key is not None:
        headers[KEY_HEADER] = key
    got, body, answered = post(base, f"/api/run/{slug}", payload, headers)
    check(got == status, (slug, key, got, status, body))
    return body, answered.get(REPLAYED.lower())


def rows(database, statement, *values):
    with sqlite3.connect(database, timeout=20) as connection:
        return connection.execute(statement, values).fetchall()


def runs_of(database, workflow_id):
    return rows(database, "SELECT COUNT(*) FROM runs WHERE workflow_id=?", workflow_id)[0][0]


def publish(base, workflow_id, **extra):
    return call(base, f"/api/workflows/{workflow_id}/publish", method="POST", status=201,
                payload={"slug": workflow_id, "title": workflow_id, "mode": "form", **extra})


def republish(base, workflow_id, **extra):
    """Publishes again what is published: the same publication, with other settings."""
    status, body, _ = post(base, f"/api/workflows/{workflow_id}/publish",
                           {"slug": workflow_id, "title": workflow_id, "mode": "form", **extra})
    check(status in (200, 201), (status, body))
    return body


def answer(value):
    return {"id": "answer", "kind": "set", "fields": {"version": value}}


def domains(base, database, made, key):
    """The run API and a published endpoint cannot name each other's runs, in either direction."""
    stored, domain = rows(database, "SELECT idempotency_key, idempotency_domain FROM runs WHERE id=?", made["run_id"])[0]
    created = rows(database, "SELECT created_at FROM published_apps WHERE slug='p163-echo'")[0][0]
    # What is stored has a shape no key of the run API can have (an id holds no colon), and says whose it is.
    check(stored.startswith("p:") and len(stored) == 42 and key not in stored, stored)
    check(domain == f"published:app-p163-echo:{created}", domain)
    before = runs_of(database, "p163-echo")
    body = {"workflow_id": "p163-echo", "input": {"prompt": "order 17"}}
    # The operator names the endpoint's stored key, read from the database, as a field and as a header: refused.
    status, refused, _ = post(base, "/api/runs", {**body, "idempotency_key": stored})
    check(status == 400 and "idempotency key" in json.dumps(refused), (status, refused))
    status, refused, _ = post(base, "/api/runs", body, {KEY_HEADER: stored})
    check(status == 400, (status, refused))
    check(runs_of(database, "p163-echo") == before)
    # The shape the endpoint stored before the domains were told apart is an ordinary key of the run API.
    old = "pub-" + "ab" * 20
    status, operator, _ = post(base, "/api/runs", {**body, "idempotency_key": old})
    check(status == 202 and operator["run_id"] != made["run_id"], (status, operator))
    check(rows(database, "SELECT idempotency_key, idempotency_domain FROM runs WHERE id=?", operator["run_id"])[0] == (old, None))
    public, replayed = run(base, "p163-echo", {"prompt": "order 17"}, old)
    check(replayed is None and public["run_id"] not in (operator["run_id"], made["run_id"]), public)
    # The caller's own text sent to the run API is the run API's run, and the endpoint still answers with its own.
    status, same_text, _ = post(base, "/api/runs", {**body, "idempotency_key": "req-shared"})
    public, replayed = run(base, "p163-echo", {"prompt": "order 17"}, "req-shared")
    check(status == 202 and replayed is None and public["run_id"] != same_text["run_id"], (same_text, public))
    again, replayed = run(base, "p163-echo", {"prompt": "order 17"}, key)
    check(replayed == "true" and again["run_id"] == made["run_id"], again)

    # A run that holds the endpoint's stored text without being the endpoint's (written by hand,
    # as a restore could leave it) is never the answer: the request is refused and starts nothing.
    status, planted, _ = post(base, "/api/runs", {**body, "idempotency_key": "planted-1"})
    check(status == 202, planted)
    first, _ = run(base, "p163-echo", {"prompt": "order 17"}, "to-plant")
    text = rows(database, "SELECT idempotency_key FROM runs WHERE id=?", first["run_id"])[0][0]
    with sqlite3.connect(database, timeout=20) as connection:
        connection.execute("UPDATE runs SET idempotency_key=NULL, idempotency_domain=NULL WHERE id=?", (first["run_id"],))
        connection.execute("UPDATE runs SET idempotency_key=? WHERE id=?", (text, planted["run_id"]))
    before = runs_of(database, "p163-echo")
    refused, replayed = run(base, "p163-echo", {"prompt": "order 17"}, "to-plant", status=409)
    check("started another way" in json.dumps(refused) and replayed is None, refused)
    check(runs_of(database, "p163-echo") == before)

    # Many at once, half through the endpoint and half through the run API, all with the same text: two runs.
    save(base, chain("p163-both", [answer("both")]))
    publish(base, "p163-both")
    answers = []

    def published():
        got, _ = run(base, "p163-both", {"prompt": "at once"}, "same-text")
        answers.append(("published", got["run_id"]))

    def operated():
        status, got, _ = post(base, "/api/runs", {"workflow_id": "p163-both", "input": {"prompt": "at once"},
                                                  "idempotency_key": "same-text"})
        answers.append(("operator", got["run_id"]) if status in (200, 202) else ("failed", status))

    threads = [threading.Thread(target=target) for target in [published, operated] * 6]
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join()
    by_way = {way: {run_id for kind, run_id in answers if kind == way} for way in ("published", "operator", "failed")}
    check(not by_way["failed"] and len(answers) == 12, answers)
    check(len(by_way["published"]) == 1 and len(by_way["operator"]) == 1 and by_way["published"] != by_way["operator"], by_way)
    check(runs_of(database, "p163-both") == 2)


def settings(base, database):
    """A key names a run for the publication, and the sign-in, that admitted it."""
    save(base, chain("p163-moved", [answer("moved")]))
    publish(base, "p163-moved")
    opened, _ = run(base, "p163-moved", {"prompt": "m"}, "moved-1")
    # Switched off and on again, described anew: the same publication, the same run.
    call(base, "/api/workflows/p163-moved/publish", method="DELETE", status=204)
    post_status, _, _ = post(base, "/api/run/p163-moved", {"prompt": "m"}, {KEY_HEADER: "moved-1"})
    check(post_status == 404, post_status)
    republish(base, "p163-moved", description="back again")
    back, replayed = run(base, "p163-moved", {"prompt": "m"}, "moved-1")
    check(replayed == "true" and back["run_id"] == opened["run_id"], back)
    # Under another slug it is still the same publication.
    status, renamed, _ = post(base, "/api/workflows/p163-moved/publish", {"slug": "p163-renamed", "title": "t", "mode": "form"})
    check(status in (200, 201) and renamed["slug"] == "p163-renamed", (status, renamed))
    there, replayed = run(base, "p163-renamed", {"prompt": "m"}, "moved-1")
    check(replayed == "true" and there["run_id"] == opened["run_id"], there)
    run(base, "p163-moved", {"prompt": "m"}, "moved-1", status=404)
    republish(base, "p163-moved")

    # The endpoint now asks for a sign-in: a run admitted without one is not handed to who signs in now.
    republish(base, "p163-moved", auth_env_var=AUTH_ENV)
    run(base, "p163-moved", {"prompt": "m"}, "moved-1", status=401)
    signed, replayed = run(base, "p163-moved", {"prompt": "m"}, "moved-1", Authorization=f"Bearer {AUTH_TOKEN}")
    check(replayed is None and signed["run_id"] != opened["run_id"], signed)
    _, replayed = run(base, "p163-moved", {"prompt": "m"}, "moved-1", Authorization=f"Bearer {AUTH_TOKEN}")
    check(replayed == "true")
    # Open to all again: the run admitted while it was open is the answer, not the signed one.
    republish(base, "p163-moved")
    open_again, replayed = run(base, "p163-moved", {"prompt": "m"}, "moved-1")
    check(replayed == "true" and open_again["run_id"] == opened["run_id"], open_again)
    check(runs_of(database, "p163-moved") == 2)


def main():
    os.environ[AUTH_ENV] = AUTH_TOKEN
    with TemporaryDirectory() as tmp:
        database = Path(tmp) / "phase163.sqlite"
        with launch(test_binary(), database) as base:
            save(base, chain("p163-echo", [answer("one")]))
            save(base, chain("p163-slow", [{"id": "pause", "kind": "wait", "wait_ms": 1_500}, answer("slow")]))
            save(base, chain("p163-keyed", [answer("keyed")]))
            save(base, chain("p163-gate", [answer("first")]))
            publish(base, "p163-echo")
            publish(base, "p163-slow")
            publish(base, "p163-keyed", auth_env_var=AUTH_ENV)

            # Without a key, as before: the same request twice is two runs.
            first, replayed = run(base, "p163-echo", {"prompt": "plain"})
            second, _ = run(base, "p163-echo", {"prompt": "plain"})
            check(first["ok"] and second["ok"] and first["run_id"] != second["run_id"] and replayed is None, (first, second))
            check(runs_of(database, "p163-echo") == 2)

            # With a key: the request sent again is the run of the first.
            key = "0b0e5b7c-6c1e-4d0a-9d55-b0f3a1c2d3e4"
            made, replayed = run(base, "p163-echo", {"prompt": "order 17"}, key)
            check(made["ok"] and made["status"] == "succeeded" and replayed is None, (made, replayed))
            again, replayed = run(base, "p163-echo", {"prompt": "order 17"}, key)
            check(replayed == "true" and again == made, (again, made, replayed))
            check(runs_of(database, "p163-echo") == 3)
            # The header's name is read whatever its case.
            lower, replayed = run(base, "p163-echo", {"prompt": "order 17"}, **{"idempotency-key": key})
            check(replayed == "true" and lower["run_id"] == made["run_id"], lower)
            # The same key with another input is another request: refused, and nothing is started.
            refused, replayed = run(base, "p163-echo", {"prompt": "order 18"}, key, status=409)
            check("idempotency key" in json.dumps(refused) and replayed is None, refused)
            check(runs_of(database, "p163-echo") == 3)
            # Another key with the same input is a new run.
            other, replayed = run(base, "p163-echo", {"prompt": "order 17"}, "req:2026/12/28#1~a.b")
            check(other["run_id"] != made["run_id"] and replayed is None, other)

            # A key that cannot be one is refused before anything is started.
            before = runs_of(database, "p163-echo")
            for bad in ("with space", "x" * 256, "tab\there"):
                refused, _ = run(base, "p163-echo", {"prompt": "bad"}, bad, status=400)
                check("Idempotency-Key" in json.dumps(refused), refused)
            status, refused, _ = post(base, "/api/run/p163-echo", {"prompt": "bad"}, raw_headers=[(KEY_HEADER, "")])
            check(status == 400, (status, refused))
            status, refused, _ = post(base, "/api/run/p163-echo", {"prompt": "bad"}, raw_headers=[(KEY_HEADER, "caf\u00e9".encode())])
            check(status == 400, (status, refused))
            check(runs_of(database, "p163-echo") == before)
            longest, _ = run(base, "p163-echo", {"prompt": "long"}, "k" * 255)
            check(longest["ok"], longest)

            # The caller's text is not what is stored, and the run API's own keys are another space.
            stored = rows(database, "SELECT idempotency_key FROM runs WHERE id=?", made["run_id"])[0][0]
            status, operator, _ = post(base, "/api/runs", {"workflow_id": "p163-echo", "input": {"prompt": "shared"},
                                                           "idempotency_key": "shared-key"})
            check(status == 202, (status, operator))
            public, replayed = run(base, "p163-echo", {"prompt": "shared"}, "shared-key")
            check(public["run_id"] != operator["run_id"] and replayed is None, (public, operator))
            # Nor can the stored form be named from outside to reach a published request's run.
            status, guessed, _ = post(base, "/api/run/p163-echo", {"prompt": "order 17"}, {KEY_HEADER: stored})
            check(status == 200 and guessed["run_id"] != made["run_id"], guessed)

            # A run started from the hosted page stays what it was when a request names it again.
            page, _ = run(base, "p163-echo", {"prompt": "from the page"}, "page-1", **{"X-Reddington-Source": "app"})
            run(base, "p163-echo", {"prompt": "from the page"}, "page-1")
            check(rows(database, "SELECT trigger_source FROM runs WHERE id=?", page["run_id"])[0][0] == "app")
            check(rows(database, "SELECT trigger_source FROM runs WHERE id=?", made["run_id"])[0][0] == "api")

            # Two requests at once with one key: one run, and both get its answer.
            answers = []

            def send():
                answers.append(run(base, "p163-slow", {"prompt": "together"}, "together-1"))

            threads = [threading.Thread(target=send) for _ in range(2)]
            for thread in threads:
                thread.start()
            for thread in threads:
                thread.join()
            check(len(answers) == 2 and answers[0][0]["run_id"] == answers[1][0]["run_id"], answers)
            check(sorted(str(flag) for _, flag in answers) == ["None", "true"], answers)
            check(all(body["ok"] and "slow" in json.dumps(body["output"]) for body, _ in answers), answers)
            check(runs_of(database, "p163-slow") == 1)

            # A publication with a key of its own: a refused caller starts nothing and uses up no key.
            denied, _ = run(base, "p163-keyed", {"prompt": "x"}, "locked-1", status=401)
            check(runs_of(database, "p163-keyed") == 0, denied)
            opened, replayed = run(base, "p163-keyed", {"prompt": "x"}, "locked-1", Authorization=f"Bearer {AUTH_TOKEN}")
            check(opened["ok"] and replayed is None, opened)
            # Sending it again still needs the publication's key.
            run(base, "p163-keyed", {"prompt": "x"}, "locked-1", status=401)
            _, replayed = run(base, "p163-keyed", {"prompt": "x"}, "locked-1", Authorization=f"Bearer {AUTH_TOKEN}")
            check(replayed == "true" and runs_of(database, "p163-keyed") == 1)

            # A publication held to its tests moves to a newer revision; a request sent again stays the run it was.
            call(base, "/api/workflows/p163-gate/tests", method="POST", status=201, payload={
                "id": "p163-ok", "name": "Runs", "input_payload": {}, "assertions": [{"type": "status_ok"}]})
            call(base, "/api/workflows/p163-gate/tests/run", method="POST", payload={})
            publish(base, "p163-gate", require_tests=True)
            early, _ = run(base, "p163-gate", {"prompt": "g"}, "gate-1")
            check("first" in json.dumps(early["output"]), early)
            save(base, chain("p163-gate", [answer("second")]), expected_revision=1)
            call(base, "/api/workflows/p163-gate/tests/run", method="POST", payload={})
            check(call(base, "/api/workflows/p163-gate/release-gate")["served_revision"] == 2)
            late, replayed = run(base, "p163-gate", {"prompt": "g"}, "gate-1")
            check(replayed == "true" and late == early, (late, early))
            fresh, replayed = run(base, "p163-gate", {"prompt": "g"}, "gate-2")
            check(replayed is None and "second" in json.dumps(fresh["output"]), fresh)

            # The run API takes the key as a header too.
            body = {"workflow_id": "p163-echo", "input": {"n": 1}}
            status, admitted, _ = post(base, "/api/runs", body, {KEY_HEADER: "hdr-1"})
            check(status == 202 and admitted["reused"] is False, (status, admitted))
            status, same, _ = post(base, "/api/runs", body, {KEY_HEADER: "hdr-1"})
            check(status == 200 and same["reused"] is True and same["run_id"] == admitted["run_id"], (status, same))
            # The header and the field are one key: either names the run, both may be sent if they agree.
            status, by_field, _ = post(base, "/api/runs", {**body, "idempotency_key": "hdr-1"})
            check(status == 200 and by_field["run_id"] == admitted["run_id"], (status, by_field))
            status, both, _ = post(base, "/api/runs", {**body, "idempotency_key": "hdr-1"}, {KEY_HEADER: "hdr-1"})
            check(status == 200 and both["run_id"] == admitted["run_id"], (status, both))
            before = runs_of(database, "p163-echo")
            status, differ, _ = post(base, "/api/runs", {**body, "idempotency_key": "hdr-2"}, {KEY_HEADER: "hdr-1"})
            check(status == 400 and "different keys" in json.dumps(differ), (status, differ))
            status, shaped, _ = post(base, "/api/runs", body, {KEY_HEADER: "not a key"})
            check(status == 400, (status, shaped))
            status, other_input, _ = post(base, "/api/runs", {"workflow_id": "p163-echo", "input": {"n": 2}}, {KEY_HEADER: "hdr-1"})
            check(status == 409, (status, other_input))
            check(runs_of(database, "p163-echo") == before)

            domains(base, database, made, key)
            settings(base, database)

            # Every request of a publication is counted, the ones that started nothing too.
            listed = {item["slug"]: item for item in call(base, "/api/published")}
            check(listed["p163-slow"]["invocation_count"] == 2 and listed["p163-keyed"]["invocation_count"] == 2, listed)
        # Nothing a caller sent as a key is in the file.
        blob = b"".join(path.read_bytes() for path in Path(tmp).glob("phase163.sqlite*"))
        for text in (key, "req:2026/12/28#1~a.b", "together-1", "locked-1", "gate-1", "k" * 255, "moved-1", "to-plant"):
            check(text.encode() not in blob, text)
        check(AUTH_TOKEN.encode() not in blob)
        check(rows(database, "PRAGMA user_version")[0][0] == 72)
    print(json.dumps({"studio_phase163_published_idempotency": "passed", "checks": CHECKS}))


if __name__ == "__main__":
    sys.exit(main())
