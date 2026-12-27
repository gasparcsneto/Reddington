"""Webhook options: Basic and JWT sign-in, the addresses and browser origins
that may call, and the body handed on as it was sent."""

import base64
import hashlib
import hmac
import http.client
import json
import os
import time
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.parse import urlparse

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, publish, save, step, wait_run

BASIC_PAIR = "hook-user:phase76-basic-pass-0123456789"
JWT_KEY = "phase76-jwt-signing-key-0123456789abcdef"
PAGE = "https://app.example"


def send(base, path, *, method="POST", body=b"{}", headers=None):
    """One call to a webhook, read as sent."""
    target = urlparse(base)
    connection = http.client.HTTPConnection(target.hostname, target.port, timeout=40)
    try:
        connection.request(method, "/api/webhooks/" + path, body if method != "OPTIONS" else None,
                           {"Content-Type": "application/json", **(headers or {})})
        response = connection.getresponse()
        raw = response.read()
        parsed = None
        if raw:
            try:
                parsed = json.loads(raw)
            except ValueError:
                parsed = raw
        return {"status": response.status, "headers": {name.lower(): value for name, value in response.getheaders()},
                "json": parsed}
    finally:
        connection.close()


def post(base, path, payload):
    """A JSON call whose refusal is read, whatever its status."""
    target = urlparse(base)
    connection = http.client.HTTPConnection(target.hostname, target.port, timeout=40)
    try:
        connection.request("POST", path, json.dumps(payload).encode(), {"Content-Type": "application/json"})
        response = connection.getresponse()
        return response.status, response.read().decode(errors="replace")
    finally:
        connection.close()


def part(value):
    return base64.urlsafe_b64encode(value).rstrip(b"=").decode()


def token(key, claims, algorithm="HS256"):
    signed = f"{part(json.dumps({'alg': algorithm, 'typ': 'JWT'}).encode())}.{part(json.dumps(claims).encode())}"
    if algorithm == "none":
        return signed + "."
    digest = hashlib.sha512 if algorithm == "HS512" else hashlib.sha256
    return f"{signed}.{part(hmac.new(key.encode(), signed.encode(), digest).digest())}"


def hooked(base, name, options=None, secret=None, schema=30):
    trigger = {"trigger_type": "webhook", "path": f"p76-{name}", "method": "POST"}
    if secret:
        trigger["secret_env"] = secret
    if options is not None:
        trigger["options"] = options
    workflow = chain(f"p76-{name}", [{"id": "keep", "kind": "set", "fields": {"kept": True}}], schema=schema, trigger=trigger)
    return publish(base, workflow)


def received(base, answer):
    """What the workflow was started with, for a call that was let in."""
    assert answer["status"] == 200 and answer["json"]["ok"], answer
    return step(wait_run(base, answer["json"]["run_id"]), "start")["output"]


def check_schema(base):
    trigger = {"trigger_type": "webhook", "path": "p76-old", "method": "POST", "options": {"raw_body": True}}
    old = chain("p76-old", [{"id": "keep", "kind": "set", "fields": {"kept": True}}], schema=29, trigger=trigger)
    refused = save(base, old, status=400)
    assert "schema_version 30" in refused["message"], refused
    for options, word in (({"auth": "basic"}, "secret_env"), ({"allowed_ips": ["office"]}, "allowed_ips"),
                          ({"allowed_origins": ["app.example"]}, "allowed_origins"), ({"unknown": 1}, "")):
        bad = chain("p76-bad", [{"id": "keep", "kind": "set", "fields": {"kept": True}}], schema=30,
                    trigger={"trigger_type": "webhook", "path": "p76-bad", "method": "POST", "options": options})
        status, refused = post(base, "/api/workflows", {"workflow": bad, "expected_revision": None})
        assert status in (400, 422) and word in refused, (options, status, refused)
    manual = chain("p76-manual", [{"id": "keep", "kind": "set", "fields": {"kept": True}}], schema=30,
                   trigger={"trigger_type": "manual", "options": {"raw_body": True}})
    assert "webhook triggers" in save(base, manual, status=400)["message"]
    # A webhook with no options is still a schema-26 workflow, and answers as it did.
    plain = hooked(base, "plain", schema=26)
    assert "options" not in json.dumps(plain)
    assert received(base, send(base, "p76-plain", body=b'{"n": 1}'))["n"] == 1


def check_basic(base):
    hooked(base, "basic", {"auth": "basic"}, secret="P76_BASIC")
    pair = lambda text: {"Authorization": "Basic " + base64.b64encode(text.encode()).decode()}
    refused = send(base, "p76-basic")
    assert refused["status"] == 401 and refused["headers"]["www-authenticate"].startswith("Basic"), refused
    for headers in (pair("hook-user:wrong"), pair("other:" + BASIC_PAIR.split(":")[1]),
                    {"Authorization": "Bearer " + BASIC_PAIR}, {"X-Reddington-Secret": BASIC_PAIR}):
        assert send(base, "p76-basic", headers=headers)["status"] == 401, headers
    started = received(base, send(base, "p76-basic", headers=pair(BASIC_PAIR), body=b'{"order": 7}'))
    assert started["order"] == 7 and "authorization" not in started["webhook"]["headers"], started


def check_jwt(base):
    hooked(base, "jwt", {"auth": "jwt"}, secret="P76_JWT_KEY")
    now = int(time.time())
    bearer = lambda text: {"Authorization": "Bearer " + text}
    good = token(JWT_KEY, {"sub": "billing-service", "scope": "orders", "exp": now + 600})
    started = received(base, send(base, "p76-jwt", headers=bearer(good), body=b'{"order": 8}'))
    # What the token claims is handed on; the token is not.
    assert started["webhook"]["jwt"]["sub"] == "billing-service" and started["webhook"]["jwt"]["scope"] == "orders", started
    assert good not in json.dumps(started)
    for name, sent in (
        ("expired", token(JWT_KEY, {"sub": "x", "exp": now - 5})),
        ("not yet", token(JWT_KEY, {"sub": "x", "nbf": now + 3600})),
        ("other key", token("another-key-entirely-0123456789", {"sub": "x", "exp": now + 600})),
        ("unsigned", token(JWT_KEY, {"sub": "x", "exp": now + 600}, "none")),
        ("other algorithm", token(JWT_KEY, {"sub": "x", "exp": now + 600}, "HS512")),
        ("the key itself", JWT_KEY),
        ("changed", good.rsplit(".", 1)[0][:-2] + "AA." + good.rsplit(".", 1)[1]),
    ):
        assert send(base, "p76-jwt", headers=bearer(sent))["status"] == 401, name
    assert send(base, "p76-jwt")["status"] == 401
    assert send(base, "p76-jwt", headers={"X-Reddington-Secret": JWT_KEY})["status"] == 401


def check_addresses(base, database):
    shut = hooked(base, "shut", {"allowed_ips": ["10.9.9.9", "2001:db8::/32"]})
    refused = send(base, "p76-shut")
    assert refused["status"] == 403 and refused["json"]["error"] == "address", refused
    events = call(base, f"/api/triggers/{shut['id']}/events")
    assert any("address not allowed" in json.dumps(event) for event in events), events
    hooked(base, "open", {"allowed_ips": ["127.0.0.0/8", "::1"]})
    assert received(base, send(base, "p76-open", body=b'{"n": 2}'))["n"] == 2


def check_origins(base):
    hooked(base, "page", {"allowed_origins": [PAGE]})
    hooked(base, "any", {"allowed_origins": ["*"]})
    hooked(base, "nopage")
    ask = {"Origin": PAGE, "Access-Control-Request-Method": "POST", "Access-Control-Request-Headers": "content-type, x-trace"}
    allowed = send(base, "p76-page", method="OPTIONS", headers=ask)
    assert allowed["status"] == 204 and allowed["headers"]["access-control-allow-origin"] == PAGE, allowed
    assert "POST" in allowed["headers"]["access-control-allow-methods"], allowed
    assert allowed["headers"]["access-control-allow-headers"] == "content-type, x-trace", allowed
    assert "origin" in allowed["headers"]["vary"].lower(), allowed
    answered = send(base, "p76-page", headers={"Origin": PAGE}, body=b'{"n": 3}')
    assert answered["headers"]["access-control-allow-origin"] == PAGE, answered
    assert received(base, answered)["n"] == 3
    # A page that is not listed is refused before the workflow, on both calls.
    for method in ("OPTIONS", "POST"):
        refused = send(base, "p76-page", method=method, headers={**ask, "Origin": "https://evil.example"})
        assert refused["status"] == 403 and "access-control-allow-origin" not in refused["headers"], refused
    # `*` lets any page in.
    anyone = send(base, "p76-any", headers={"Origin": "https://evil.example"})
    assert anyone["status"] == 200 and anyone["headers"]["access-control-allow-origin"] == "*", anyone
    # A webhook that lists no origin answers a page elsewhere as it always did, and so does a path that is no webhook.
    # The local workflow webhooks share the prefix and are another handler's: never opened.
    for path in ("p76-nopage", "p76-does-not-exist", "local/v1/p76", "local/v1/p76/more"):
        for method in ("OPTIONS", "POST"):
            refused = send(base, path, method=method, headers=ask)
            assert refused["status"] == 403 and refused["json"]["error"] == "origin", (path, method, refused)
    # Without an Origin header nothing changes: a server calling the webhook is not a page.
    assert send(base, "p76-nopage")["status"] == 200
    target = urlparse(base)
    connection = http.client.HTTPConnection(target.hostname, target.port, timeout=40)
    try:
        # The Studio's own API is not opened to other pages by any of this.
        connection.request("GET", "/api/workflows", headers={"Origin": PAGE})
        response = connection.getresponse()
        response.read()
        assert response.status == 403, response.status
        connection.request("OPTIONS", "/api/workflows", headers={"Origin": PAGE, "Access-Control-Request-Method": "GET"})
        response = connection.getresponse()
        response.read()
        assert response.status == 403, response.status
    finally:
        connection.close()


def check_raw_body(base):
    hooked(base, "raw", {"raw_body": True})
    hooked(base, "parsed")
    sent = b'{"amount": 10.50,  "note": "as  sent"}\n'
    raw = received(base, send(base, "p76-raw", body=sent))
    assert raw["body"] == sent.decode() and raw["webhook"]["body"] == sent.decode(), raw
    assert "amount" not in raw
    parsed = received(base, send(base, "p76-parsed", body=sent))
    assert parsed["amount"] == 10.5 and parsed["webhook"]["body"] == {"amount": 10.5, "note": "as  sent"}, parsed
    # Text that is not JSON arrives whole too.
    form = received(base, send(base, "p76-raw", body=b"a=1&b=two&c=%20three"))
    assert form["body"] == "a=1&b=two&c=%20three", form
    # A body that reads as carrying a credential is not kept, raw or not.
    keyed = received(base, send(base, "p76-raw", body=b"a=1&api_key=sk-abcdefghijklmnopqrstuvwxyz012345"))
    assert "sk-abcdefghijklmnopqrstuvwxyz012345" not in json.dumps(keyed) and "redacted" in keyed["body"], keyed


def main():
    binary = test_binary()
    with TemporaryDirectory() as tmp:
        database = Path(tmp) / "phase76.sqlite"
        os.environ.update({"P76_BASIC": BASIC_PAIR, "P76_JWT_KEY": JWT_KEY})
        with launch(binary, database) as base:
            check_schema(base)
            check_basic(base)
            check_jwt(base)
            check_addresses(base, database)
            check_origins(base)
            check_raw_body(base)
            listed = json.dumps([call(base, "/api/triggers"), call(base, "/api/workflows")])
            assert BASIC_PAIR not in listed and JWT_KEY not in listed
        stored = b"".join(path.read_bytes() for path in Path(tmp).iterdir() if path.name.startswith("phase76.sqlite"))
        for secret in (BASIC_PAIR, BASIC_PAIR.split(":")[1], JWT_KEY, base64.b64encode(BASIC_PAIR.encode()).decode()):
            assert secret.encode() not in stored, "a webhook credential was stored"
    print("phase 76 webhook options smoke passed")


if __name__ == "__main__":
    main()
