"""Listening for one test call on a webhook trigger, through the real server.

An editor asks the Studio to listen; the trigger's test URL then takes one
call, also while the trigger is paused, runs the workflow with it and shows
what arrived. Checked here: the test URL is no second door (it answers only
while someone listens, only once, and only to a caller the live URL would let
in), what is shown carries no credential, and the live URL is unchanged.

Not waited for here: the two minutes after which listening ends by itself.
The unit tests of `src/webhook_listen.rs` cover that with a clock of their own.
"""
import http.client
import json
import os
import sys
import time
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.parse import urlparse

from server_harness import launch, test_binary
from studio_phase107_api_keys_smoke import cli
from studio_phase60_stop_and_respond_smoke import chain, fired, publish, step, transform, wait_run

SECRET = "p153-webhook-secret-0123456789abcdef"
PAGE = "https://shop.example"
PUBLIC_HOST = "hooks.example.test"
TEST = "/api/webhook-tests/"
LIVE = "/api/webhooks/"


def send(base, path, *, method="POST", payload=None, headers=None, token=None, host=None, raw=None):
    """One call, read as answered: `(status, json or text, headers)`."""
    target = urlparse(base)
    sent = dict(headers or {})
    body = raw
    if payload is not None:
        body = json.dumps(payload).encode()
    if body is not None:
        sent.setdefault("Content-Type", "application/json")
    if token:
        sent["Authorization"] = f"Bearer {token}"
    if host:
        sent["Host"] = host
    connection = http.client.HTTPConnection(target.hostname, target.port, timeout=40)
    try:
        connection.request(method, path, body, sent)
        response = connection.getresponse()
        data = response.read()
        try:
            parsed = json.loads(data) if data else None
        except ValueError:
            parsed = data.decode(errors="replace")
        return response.status, parsed, {name.lower(): value for name, value in response.getheaders()}
    finally:
        connection.close()


def hooked(base, name, *, secret=None, options=None, mode=None, nodes=None, schema=30):
    trigger = {"trigger_type": "webhook", "path": f"p153-{name}", "method": "POST"}
    if secret:
        trigger["secret_env"] = secret
    if options is not None:
        trigger["options"] = options
    if mode:
        trigger["response_mode"] = mode
    nodes = nodes or [{"id": "keep", "kind": "set", "fields": {"kept": True}}]
    return publish(base, chain(f"p153-{name}", nodes, schema=schema, trigger=trigger))


def listen(base, registration, token=None, status=200):
    answered, shown, _ = send(base, f"/api/triggers/{registration['id']}/listen", payload={}, token=token)
    assert answered == status, (answered, shown)
    return shown


def shown(base, registration, token=None, status=200):
    answered, state, _ = send(base, f"/api/triggers/{registration['id']}/listen", method="GET", token=token)
    assert answered == status, (answered, state)
    return state


def settled(base, registration, timeout=30):
    """What is shown once the call that arrived has been answered."""
    deadline = time.time() + timeout
    while True:
        state = shown(base, registration)
        if state["state"] == "received" and state["received"].get("answered"):
            return state
        assert time.time() < deadline, state
        time.sleep(0.05)


def one_call_while_listening(base):
    orders = hooked(base, "orders", secret="P153_SECRET")
    signed = {"X-Reddington-Secret": SECRET}
    path = "p153-orders"

    # Nobody listens: the test URL is not a second way in.
    assert shown(base, orders) == {"state": "idle"}
    status, refused, _ = send(base, TEST + path, payload={"order": 1}, headers=signed)
    assert status == 404 and refused["error"] == "not_listening", (status, refused)
    # A caller without the secret is refused as on the live URL, listening or not.
    assert send(base, TEST + path, payload={"order": 1})[0] == 401
    assert send(base, TEST + "p153-nowhere", payload={})[0] == 404
    before = len(fired_now(base, orders))

    started = listen(base, orders)
    assert started["state"] == "listening" and started["test_path"] == TEST + path, started
    left = started["expires_ms"] - time.time() * 1000
    assert 110_000 < left <= 120_000, left
    assert shown(base, orders) == started

    # Calls that the live URL would refuse are refused, and do not use up the one call.
    assert send(base, TEST + path, payload={"order": 1})[0] == 401
    assert send(base, TEST + path, payload={"order": 1}, headers={"X-Reddington-Secret": "wrong"})[0] == 401
    status, wrong, _ = send(base, TEST + path, method="GET", headers=signed)
    assert status == 400 and "POST" in wrong["message"], (status, wrong)
    assert shown(base, orders)["state"] == "listening"

    # The one call.
    body = {"order": 7, "customer": {"name": "Ada"}, "note": "first"}
    status, answer, _ = send(base, TEST + path + "?source=shop&n=2", payload=body,
                             headers={**signed, "X-Shop": "demo", "Cookie": "session=abc", "X-Api-Key": "k-123"})
    assert status == 200 and answer["ok"] is True and answer["status"] == "succeeded", (status, answer)
    state = settled(base, orders)
    received = state["received"]
    assert received["method"] == "POST" and received["body"] == body, received
    assert received["query"] == {"source": "shop", "n": "2"}, received["query"]
    assert received["headers"]["x-shop"] == "demo", received["headers"]
    # What is shown is what the workflow was handed: no header that carries a credential.
    for name in ("x-reddington-secret", "cookie", "x-api-key", "authorization"):
        assert name not in received["headers"], name
    assert SECRET not in json.dumps(state) and "session=abc" not in json.dumps(state), state
    assert received["run_id"] == answer["run_id"] and received["answered"] == 200, received
    assert state["test_path"] == TEST + path

    # It was a real run of the workflow with that call.
    run = wait_run(base, answer["run_id"])
    start = step(run, "start")["output"]
    assert run["state"] == "succeeded" and start["order"] == 7 and start["webhook"]["body"] == body, start
    assert start["webhook"]["query"]["source"] == "shop" and start["webhook"]["path"] == path, start
    assert SECRET not in json.dumps(run), "the secret reached the run"
    events = fired(base, orders, before + 1)
    assert events[0]["run_id"] == answer["run_id"] and events[0]["payload_preview"].startswith("test call · "), events[0]

    # Only once.
    status, refused, _ = send(base, TEST + path, payload={"order": 8}, headers=signed)
    assert status == 404 and refused["error"] == "not_listening", (status, refused)
    assert shown(base, orders)["received"]["body"] == body

    # The live URL answers as it always did, and is not shown as a test call.
    status, live, _ = send(base, LIVE + path, payload={"order": 9}, headers=signed)
    assert status == 200 and live["ok"] is True, (status, live)
    assert shown(base, orders)["received"]["body"] == body
    assert not fired(base, orders, before + 2)[0]["payload_preview"].startswith("test call"), "a live call"

    # Listening again starts anew: what arrived before is dropped, one more call is taken.
    again = listen(base, orders)
    assert again["state"] == "listening" and "received" not in again, again
    assert send(base, TEST + path, payload={"order": 10}, headers=signed)[0] == 200
    assert settled(base, orders)["received"]["body"] == {"order": 10}

    # Stopping forgets it.
    listen(base, orders)
    assert send(base, f"/api/triggers/{orders['id']}/listen", method="DELETE")[0] == 204
    assert shown(base, orders) == {"state": "idle"}
    assert send(base, TEST + path, payload={"order": 11}, headers=signed)[0] == 404
    assert send(base, f"/api/triggers/{orders['id']}/listen", method="DELETE")[0] == 204
    return orders


def fired_now(base, registration):
    status, events, _ = send(base, f"/api/triggers/{registration['id']}/events", method="GET")
    assert status == 200, events
    return events


def while_paused(base):
    """A paused trigger refuses live calls and still takes the test call."""
    draft = hooked(base, "draft")
    path = "p153-draft"
    status, _, _ = send(base, f"/api/triggers/{draft['id']}", method="PATCH", payload={"enabled": False})
    assert status == 200
    status, paused, _ = send(base, LIVE + path, payload={"n": 1})
    assert status == 409 and paused["error"] == "paused", (status, paused)
    # Not listening: the test URL of a paused trigger is closed too.
    assert send(base, TEST + path, payload={"n": 1})[0] == 404

    listen(base, draft)
    status, answer, _ = send(base, TEST + path, payload={"n": 2})
    assert status == 200 and answer["ok"] is True, (status, answer)
    assert step(wait_run(base, answer["run_id"]), "start")["output"]["webhook"]["body"] == {"n": 2}
    assert settled(base, draft)["received"]["run_id"] == answer["run_id"]
    # The trigger is still paused for everyone else.
    assert send(base, LIVE + path, payload={"n": 3})[0] == 409
    assert send(base, TEST + path, payload={"n": 3})[0] == 404
    status, triggers, _ = send(base, "/api/triggers", method="GET")
    assert next(item for item in triggers if item["id"] == draft["id"])["enabled"] is False


def other_answers(base):
    """The caller of the test URL is answered as the live URL would answer."""
    quick = hooked(base, "quick", mode="immediately", schema=29)
    listen(base, quick)
    status, answer, _ = send(base, TEST + "p153-quick", payload={"n": 1})
    assert status == 202 and answer["status"] == "queued", (status, answer)
    state = settled(base, quick)
    assert state["received"]["run_id"] == answer["run_id"] and state["received"]["answered"] == 202, state

    reply = hooked(base, "reply", mode="respond_node", schema=29, nodes=[
        transform("reply", operation="respond", status_code=201, value_path=["webhook", "body"])])
    listen(base, reply)
    status, answer, _ = send(base, TEST + "p153-reply", payload={"n": 5})
    assert status == 201 and answer == {"n": 5}, (status, answer)
    state = settled(base, reply)
    assert state["received"]["answered"] == 201 and state["received"]["run_id"], state
    assert wait_run(base, state["received"]["run_id"])["state"] == "succeeded"

    # A body that is not JSON arrives as the live URL hands it on.
    text = hooked(base, "text", options={"raw_body": True})
    listen(base, text)
    status, answer, _ = send(base, TEST + "p153-text", raw=b"plain words", headers={"Content-Type": "text/plain"})
    assert status == 200, (status, answer)
    assert settled(base, text)["received"]["body"] == "plain words"


def pages_and_refusals(base):
    """A page on another site is let in only where the trigger lists it, as on the live URL."""
    page = hooked(base, "page", options={"allowed_origins": [PAGE]})
    path = TEST + "p153-page"
    ask = {"Origin": PAGE, "Access-Control-Request-Method": "POST", "Access-Control-Request-Headers": "content-type"}
    status, _, headers = send(base, path, method="OPTIONS", headers=ask)
    assert status == 204 and headers["access-control-allow-origin"] == PAGE, (status, headers)
    listen(base, page)
    status, refused, _ = send(base, path, payload={"n": 1}, headers={"Origin": "https://evil.example"})
    assert status == 403 and refused["error"] == "origin", (status, refused)
    assert shown(base, page)["state"] == "listening"
    status, answer, headers = send(base, path, payload={"n": 2}, headers={"Origin": PAGE})
    assert status == 200 and headers["access-control-allow-origin"] == PAGE, (status, headers)
    assert settled(base, page)["received"]["body"] == {"n": 2}

    # Only the listed addresses, when the trigger lists any.
    office = hooked(base, "office", options={"allowed_ips": ["203.0.113.0/24"]})
    listen(base, office)
    status, refused, _ = send(base, TEST + "p153-office", payload={"n": 1})
    assert status == 403 and refused["error"] == "address", (status, refused)
    assert shown(base, office)["state"] == "listening"

    # A body over the limit of the live URL is refused before anything is taken.
    big = hooked(base, "big")
    listen(base, big)
    assert send(base, TEST + "p153-big", raw=b'{"x":"' + b"a" * 70_000 + b'"}')[0] == 413
    assert shown(base, big)["state"] == "listening"

    # Only webhook triggers, and only ones that exist.
    timed = publish(base, chain("p153-timed", [{"id": "keep", "kind": "set", "fields": {"kept": True}}],
                                trigger={"trigger_type": "schedule", "schedule": "@every 1h"}))
    status, refused, _ = send(base, f"/api/triggers/{timed['id']}/listen", payload={})
    assert status == 400 and "webhook" in refused["message"], (status, refused)
    assert send(base, "/api/triggers/p153-nobody/listen", payload={})[0] == 404
    assert send(base, "/api/triggers/p153-nobody/listen", method="GET")[0] == 404


def only_so_many(base):
    """32 triggers listen at once; the next is refused until one is done."""
    made = [hooked(base, f"many-{index}") for index in range(33)]
    # Count from what is already listening in this server (the earlier checks left some).
    status, _, _ = send(base, "/api/triggers", method="GET")
    assert status == 200
    listening = 0
    refused = None
    for registration in made:
        status, answer, _ = send(base, f"/api/triggers/{registration['id']}/listen", payload={})
        if status == 409:
            refused = (registration, answer)
            break
        assert status == 200, (status, answer)
        listening += 1
    assert refused and "already listening" in refused[1]["message"], (listening, refused)
    # The earlier checks left two listening (the address and the size refusals).
    assert listening == 30, listening
    # One of them receives its call: there is room again.
    assert send(base, TEST + "p153-many-0", payload={"n": 1})[0] == 200
    assert listen(base, refused[0])["state"] == "listening"
    for registration in made:
        send(base, f"/api/triggers/{registration['id']}/listen", method="DELETE")
    return listening


def kept_in_this_process(binary, tmp):
    """What is listened for lives in the server's memory: a restart forgets it, the database never held it."""
    database = Path(tmp) / "restart.sqlite"
    with launch(binary, database) as base:
        kept = hooked(base, "kept", secret="P153_SECRET")
        listen(base, kept)
        assert send(base, TEST + "p153-kept", payload={"marker": "p153-only-in-memory"},
                    headers={"X-Reddington-Secret": SECRET})[0] == 200
        assert settled(base, kept)["received"]["body"] == {"marker": "p153-only-in-memory"}
        listen(base, kept)
    with launch(binary, database) as base:
        assert shown(base, kept) == {"state": "idle"}
        assert send(base, TEST + "p153-kept", payload={}, headers={"X-Reddington-Secret": SECRET})[0] == 404
    stored = b"".join(path.read_bytes() for path in Path(tmp).glob("restart.sqlite*"))
    assert SECRET.encode() not in stored, "the secret was written to the database"


def outside_callers(binary, tmp):
    """Under a public host name the test URL answers like the live one; the listening routes do not."""
    os.environ["REDDINGTON_PUBLIC_HOSTS"] = PUBLIC_HOST
    try:
        with launch(binary, Path(tmp) / "public.sqlite") as base:
            public = hooked(base, "public")
            listen(base, public)
            for path in (f"/api/triggers/{public['id']}/listen", "/api/triggers"):
                assert send(base, path, method="GET", host=PUBLIC_HOST)[0] == 403, path
            assert send(base, f"/api/triggers/{public['id']}/listen", payload={}, host=PUBLIC_HOST)[0] == 403
            assert send(base, TEST + "p153-public", payload={"n": 1}, host="evil.example.test")[0] == 403
            assert shown(base, public)["state"] == "listening"
            status, answer, _ = send(base, TEST + "p153-public", payload={"n": 2}, host=PUBLIC_HOST)
            assert status == 200 and answer["ok"] is True, (status, answer)
    finally:
        os.environ.pop("REDDINGTON_PUBLIC_HOSTS", None)


def with_sign_in(binary, tmp):
    """Listening is an editor's; the test URL itself needs no member, like the live URL."""
    os.environ["REDDINGTON_AUTH_FILE"] = str(Path(tmp) / "members.json")
    try:
        owner = cli(binary, "auth-entry", "olga", "owner", "--write")["token"]
        builder = cli(binary, "api-key", "builder", "editor", "--write")["token"]
        reader = cli(binary, "api-key", "reader", "viewer", "--write")["token"]
        with launch(binary, Path(tmp) / "members.sqlite") as base:
            status, session, _ = send(base, "/api/session", payload={"id": "olga", "token": owner})
            assert status == 200, session
            workflow = chain("p153-members", [{"id": "keep", "kind": "set", "fields": {"kept": True}}], schema=30,
                             trigger={"trigger_type": "webhook", "path": "p153-members", "method": "POST"})
            assert send(base, "/api/workflows", payload={"workflow": workflow, "expected_revision": None}, token=builder)[0] == 201
            status, synced, _ = send(base, "/api/triggers/sync", payload={"workflow_id": workflow["id"], "workflow": workflow},
                                     token=session["token"])
            assert status == 200 and synced["triggers"], (status, synced)
            registration = synced["triggers"][0]
            route = f"/api/triggers/{registration['id']}/listen"
            for method in ("GET", "POST", "DELETE"):
                assert send(base, route, method=method, payload={} if method == "POST" else None)[0] == 401, method
            assert send(base, route, payload={}, token=reader)[0] == 403
            assert send(base, route, method="DELETE", token=reader)[0] == 403
            # Not listening yet, so the open test URL takes nothing.
            assert send(base, TEST + "p153-members", payload={"n": 1})[0] == 404
            started = listen(base, registration, token=builder)
            assert started["state"] == "listening"
            # The caller of the test URL is the other service: it has no session.
            status, answer, _ = send(base, TEST + "p153-members", payload={"n": 2})
            assert status == 200 and answer["ok"] is True, (status, answer)
            reading = send(base, route, method="GET", token=reader)
            events = send(base, f"/api/triggers/{registration['id']}/events", method="GET", token=reader)
            # A viewer reads what was listened for exactly where a viewer reads the trigger's history.
            assert reading[0] == events[0], (reading[0], events[0])
            state = shown(base, registration, token=builder)
            assert state["state"] == "received" and state["received"]["body"] == {"n": 2}, state
            return reading[0]
    finally:
        os.environ.pop("REDDINGTON_AUTH_FILE", None)


def main():
    saved = {name: os.environ.get(name) for name in ("P153_SECRET", "REDDINGTON_AUTH_FILE", "REDDINGTON_PUBLIC_HOSTS")}
    for name in ("REDDINGTON_AUTH_FILE", "REDDINGTON_PUBLIC_HOSTS"):
        os.environ.pop(name, None)
    os.environ["P153_SECRET"] = SECRET
    binary = test_binary()
    report = {}
    try:
        with TemporaryDirectory() as tmp:
            with launch(binary, Path(tmp) / "listen.sqlite") as base:
                one_call_while_listening(base)
                while_paused(base)
                other_answers(base)
                pages_and_refusals(base)
                report["listening_at_once"] = only_so_many(base)
            kept_in_this_process(binary, tmp)
            outside_callers(binary, tmp)
            report["viewer_reads"] = with_sign_in(binary, tmp)
    finally:
        for name, value in saved.items():
            if value is None:
                os.environ.pop(name, None)
            else:
                os.environ[name] = value
    print(json.dumps({"studio_phase153_webhook_test_call": "passed", **report}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
