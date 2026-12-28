"""Phase 164: a webhook whose callers sign the body.

The caller holds the same secret as the server and sends, in a header, the
HMAC-SHA256 of the bytes it posts: the form GitHub, Shopify and others
use. The secret itself never travels. A real server; the signatures are
made here with Python's own hmac, not with the code under test.
"""
import base64
import hashlib
import hmac
import json
import os
import sys
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, publish, save, step, wait_run
from studio_phase76_webhook_options_smoke import post, send

SECRET_ENV = "P164_SIGNING"
SECRET = "p164-" + "signing-secret-0123456789abcdef"
OTHER = "p164-" + "another-secret-0123456789abcdef"
HUB = "X-Hub-Signature-256"
CHECKS = 0


def check(condition, detail=None):
    global CHECKS
    CHECKS += 1
    assert condition, detail


def digest(body, key=SECRET):
    return hmac.new(key.encode(), body, hashlib.sha256).digest()


def hooked(base, name, options, secret=SECRET_ENV):
    trigger = {"trigger_type": "webhook", "path": f"p164-{name}", "method": "POST", "options": options}
    if secret:
        trigger["secret_env"] = secret
    return publish(base, chain(f"p164-{name}", [{"id": "keep", "kind": "set", "fields": {"kept": True}}], schema=30, trigger=trigger))


def refused_at_save(base, options, word, secret=SECRET_ENV):
    trigger = {"trigger_type": "webhook", "path": "p164-bad", "method": "POST", "options": options}
    if secret:
        trigger["secret_env"] = secret
    bad = chain("p164-bad", [{"id": "keep", "kind": "set", "fields": {"kept": True}}], schema=30, trigger=trigger)
    status, text = post(base, "/api/workflows", {"workflow": bad, "expected_revision": None})
    check(status in (400, 422) and word in text, (options, status, text))


def started(base, answer):
    check(answer["status"] == 200 and answer["json"]["ok"], answer)
    return step(wait_run(base, answer["json"]["run_id"]), "start")["output"]


def main():
    os.environ[SECRET_ENV] = SECRET
    with TemporaryDirectory() as tmp:
        database = Path(tmp) / "phase164.sqlite"
        with launch(test_binary(), database) as base:
            # What cannot be saved.
            refused_at_save(base, {"auth": "signature"}, "secret_env", secret=None)
            refused_at_save(base, {"auth": "basic", "signature_header": "X-Signature"}, "signature_header")
            refused_at_save(base, {"signature_header": "X-Signature"}, "signature_header")
            for name in ("Authorization", "Cookie", "X-Reddington-Secret", "with space", "x" * 65):
                refused_at_save(base, {"auth": "signature", "signature_header": name}, "signature_header")
            refused_at_save(base, {"auth": "signature", "files": True}, "files")
            refused_at_save(base, {"auth": "hmac"}, "")

            hook = hooked(base, "hub", {"auth": "signature"})
            body = '{"order": 7, "note": "caf\u00e9 \u2615"}'.encode()
            mac = digest(body)
            sent = "sha256=" + mac.hex()

            # Signed as GitHub signs: let in, and the workflow is handed the body.
            got = started(base, send(base, "p164-hub", body=body, headers={HUB: sent}))
            check(got["order"] == 7 and got["note"] == "caf\u00e9 \u2615", got)
            # The signature did its work: it is not handed on.
            check(HUB.lower() not in got["webhook"]["headers"] and mac.hex() not in json.dumps(got), got)
            # The same signature in the other forms a sender may use.
            for form in (mac.hex(), mac.hex().upper(), "SHA256=" + mac.hex(), base64.b64encode(mac).decode(),
                         "sha256=" + base64.b64encode(mac).decode()):
                check(send(base, "p164-hub", body=body, headers={HUB: form})["status"] == 200, form)
            # The header's name in another case.
            check(send(base, "p164-hub", body=body, headers={HUB.lower(): sent})["status"] == 200)

            # What is not let in.
            refused = {
                "no signature": {},
                "an empty one": {HUB: ""},
                "only the prefix": {HUB: "sha256="},
                "another key": {HUB: "sha256=" + digest(body, OTHER).hex()},
                "another body's": {HUB: "sha256=" + digest(body + b" ").hex()},
                "one digit off": {HUB: "sha256=" + mac.hex()[:-1] + ("0" if mac.hex()[-1] != "0" else "1")},
                "cut short": {HUB: "sha256=" + mac.hex()[:40]},
                "sha1 of it": {HUB: "sha1=" + hmac.new(SECRET.encode(), body, hashlib.sha1).hexdigest()},
                "the plain hash": {HUB: "sha256=" + hashlib.sha256(body).hexdigest()},
                "the secret as the signature": {HUB: SECRET},
                "the secret itself": {"X-Reddington-Secret": SECRET},
                "the secret as bearer": {"Authorization": "Bearer " + SECRET},
                "another header": {"X-Signature": sent},
            }
            for name, headers in refused.items():
                answer = send(base, "p164-hub", body=body, headers=headers)
                check(answer["status"] == 401, (name, answer))
            # A good signature goes with its body only.
            for other in (body + b"\n", body.replace(b"7", b"8"), b"", b"{}"):
                check(send(base, "p164-hub", body=other, headers={HUB: sent})["status"] == 401, other)
            runs = call(base, "/api/workflows/p164-hub/runs")
            check(len(runs) == 7, len(runs))
            events = call(base, f"/api/triggers/{hook['id']}/events")
            check(sum(1 for event in events if event.get("status") == "rejected") >= len(refused), events[:3])

            # An empty body is signed like any other.
            empty = "sha256=" + digest(b"").hex()
            check(send(base, "p164-hub", body=b"", headers={HUB: empty})["status"] == 200)
            check(send(base, "p164-hub", body=body, headers={HUB: empty})["status"] == 401)
            # No time is signed: a call that was let in is let in again as sent (see the limits).
            check(send(base, "p164-hub", body=body, headers={HUB: sent})["status"] == 200)

            # A sender with a header of its own, and base64.
            hooked(base, "shop", {"auth": "signature", "signature_header": "X-Shopify-Hmac-Sha256"})
            order = b'{"id": 820982911946154508, "total_price": "199.00"}'
            shop = base64.b64encode(digest(order)).decode()
            got = started(base, send(base, "p164-shop", body=order, headers={"X-Shopify-Hmac-Sha256": shop}))
            check(got["id"] == 820982911946154508 and "x-shopify-hmac-sha256" not in got["webhook"]["headers"], got)
            check(send(base, "p164-shop", body=order, headers={HUB: "sha256=" + digest(order).hex()})["status"] == 401)

            # The body handed on as text is signed as the bytes that were sent.
            hooked(base, "text", {"auth": "signature", "raw_body": True})
            text = "line one\nline two  \u00e9\n".encode()
            got = started(base, send(base, "p164-text", body=text, headers={HUB: "sha256=" + digest(text).hex(),
                                                                         "Content-Type": "text/plain"}))
            check(text.decode() in json.dumps(got, ensure_ascii=False).replace("\\n", "\n"), got)
            check(send(base, "p164-text", body=text.strip(), headers={HUB: "sha256=" + digest(text).hex()})["status"] == 401)

            # The other sign-ins are as they were: the secret itself still opens a trigger that asks for it.
            hooked(base, "plain", {"allowed_origins": ["*"]})
            check(send(base, "p164-plain", headers={"X-Reddington-Secret": SECRET})["status"] == 200)
            check(send(base, "p164-plain", body=body, headers={HUB: sent})["status"] == 401)

            # The trigger says how callers sign in, and holds no secret.
            listed = json.dumps([call(base, "/api/triggers"), call(base, "/api/workflows/p164-shop")])
            check('"auth": "signature"' in listed and "X-Shopify-Hmac-Sha256" in listed, listed[:400])
            check(SECRET not in listed and SECRET_ENV in listed)
        stored = b"".join(path.read_bytes() for path in Path(tmp).iterdir() if path.name.startswith("phase164.sqlite"))
        check(SECRET.encode() not in stored, "the signing secret was stored")
        for kept in (mac.hex(), shop, base64.b64encode(mac).decode()):
            check(kept.encode() not in stored, "a signature was stored")
    print(json.dumps({"studio_phase164_webhook_signature": "passed", "checks": CHECKS}))


if __name__ == "__main__":
    sys.exit(main())
