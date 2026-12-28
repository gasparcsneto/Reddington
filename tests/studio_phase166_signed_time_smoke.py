"""Phase 166: a webhook whose callers sign the time with the body.

The two forms in wide use: Stripe's (`Stripe-Signature: t=…,v1=…` over
`<t>.<body>`) and Slack's (`X-Slack-Signature: v0=…` with
`X-Slack-Request-Timestamp`, over `v0:<t>:<body>`). A call caught on its
way is refused once its time is more than five minutes from the server's
clock. A real server; the signatures are made here with Python's own
hmac, not with the code under test, and no service is called.
"""
import hashlib
import hmac
import json
import os
import sys
import time
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, publish, step, wait_run
from studio_phase76_webhook_options_smoke import post, send

SECRET_ENV = "P166_SIGNING"
SECRET = "p166-" + "signing-secret-0123456789abcdef"
OLD = "p166-" + "replaced-secret-0123456789abcdef"
STRIPE = "Stripe-Signature"
SLACK = "X-Slack-Signature"
SLACK_TIME = "X-Slack-Request-Timestamp"
CHECKS = 0


def check(condition, detail=None):
    global CHECKS
    CHECKS += 1
    assert condition, detail


def mac(text, body, key=SECRET):
    return hmac.new(key.encode(), text.encode() + body, hashlib.sha256).hexdigest()


def stripe(body, at=None, key=SECRET):
    at = int(time.time()) if at is None else at
    return {STRIPE: f"t={at},v1={mac(f'{at}.', body, key)}"}


def slack(body, at=None, key=SECRET):
    at = int(time.time()) if at is None else at
    return {SLACK_TIME: str(at), SLACK: "v0=" + mac(f"v0:{at}:", body, key)}


def hooked(base, name, options):
    trigger = {"trigger_type": "webhook", "path": f"p166-{name}", "method": "POST", "secret_env": SECRET_ENV, "options": options}
    return publish(base, chain(f"p166-{name}", [{"id": "keep", "kind": "set", "fields": {"kept": True}}], schema=30, trigger=trigger))


def refused_at_save(base, options, word, secret=SECRET_ENV):
    trigger = {"trigger_type": "webhook", "path": "p166-bad", "method": "POST", "options": options}
    if secret:
        trigger["secret_env"] = secret
    bad = chain("p166-bad", [{"id": "keep", "kind": "set", "fields": {"kept": True}}], schema=30, trigger=trigger)
    status, text = post(base, "/api/workflows", {"workflow": bad, "expected_revision": None})
    check(status in (400, 422) and word in text, (options, status, text[:300]))


def started(base, answer):
    check(answer["status"] == 200 and answer["json"]["ok"], answer)
    return step(wait_run(base, answer["json"]["run_id"]), "start")["output"]


def let_in(base, path, body, headers):
    return send(base, path, body=body, headers=headers)["status"] == 200


def main():
    os.environ[SECRET_ENV] = SECRET
    with TemporaryDirectory() as tmp:
        database = Path(tmp) / "phase166.sqlite"
        with launch(test_binary(), database) as base:
            # What cannot be saved.
            refused_at_save(base, {"auth": "signature", "signature_time": "stripe"}, "secret_env", secret=None)
            refused_at_save(base, {"auth": "basic", "signature_time": "stripe"}, "signature_time")
            refused_at_save(base, {"signature_time": "slack"}, "signature_time")
            refused_at_save(base, {"auth": "signature", "signature_time": "stripe", "signature_header": "X-Signature"}, "signature_header")
            refused_at_save(base, {"auth": "signature", "signature_time": "slack", "files": True}, "files")
            refused_at_save(base, {"auth": "signature", "signature_time": "github"}, "")
            refused_at_save(base, {"auth": "signature", "signature_time": 300}, "")

            body = '{"id": "evt_1", "type": "invoice.paid", "note": "caf\u00e9"}'.encode()
            now = int(time.time())

            # --- The Stripe form ---
            hook = hooked(base, "stripe", {"auth": "signature", "signature_time": "stripe"})
            good = stripe(body)
            got = started(base, send(base, "p166-stripe", body=body, headers=good))
            check(got["id"] == "evt_1" and got["note"] == "caf\u00e9", got)
            # The signature did its work: it is not handed on.
            check(STRIPE.lower() not in got["webhook"]["headers"] and good[STRIPE].split("v1=")[1] not in json.dumps(got), got)
            # Near the server's time, either way.
            check(let_in(base, "p166-stripe", body, stripe(body, now - 240)))
            check(let_in(base, "p166-stripe", body, stripe(body, now + 240)))
            # A call caught on its way and sent again later: correctly signed for a time that has passed.
            for at in (now - 400, now - 3_600, now - 86_400, 0, now + 400, now + 86_400):
                check(not let_in(base, "p166-stripe", body, stripe(body, at)), at)
            # The time changed to now, with the signature made for the old one.
            caught = stripe(body, now - 3_600)
            fresh = {STRIPE: f"t={int(time.time())},v1=" + caught[STRIPE].split("v1=")[1]}
            check(not let_in(base, "p166-stripe", body, fresh))
            # While a secret is replaced the sender signs with both: either lets in; the old one alone does not.
            at = int(time.time())
            both = {STRIPE: f"t={at},v1={mac(f'{at}.', body, OLD)},v1={mac(f'{at}.', body)}"}
            check(let_in(base, "p166-stripe", body, both))
            check(not let_in(base, "p166-stripe", body, stripe(body, key=OLD)))
            # What is not this form.
            at = int(time.time())
            wrong = {
                "no header": {},
                "no time": {STRIPE: "v1=" + mac(f"{at}.", body)},
                "another scheme only": {STRIPE: f"t={at},v0={mac(f'{at}.', body)}"},
                "two times": {STRIPE: f"t={at},t={at},v1={mac(f'{at}.', body)}"},
                "a time with a sign": {STRIPE: f"t=+{at},v1={mac(f'+{at}.', body)}"},
                "a time with a fraction": {STRIPE: f"t={at}.0,v1={mac(f'{at}.0.', body)}"},
                "the body alone signed": {STRIPE: f"t={at},v1={mac('', body)}"},
                "the body alone, in the other header": {"X-Hub-Signature-256": "sha256=" + mac("", body)},
                "the Slack form": slack(body),
                "cut short": {STRIPE: f"t={at},v1={mac(f'{at}.', body)[:40]}"},
                "the secret itself": {"X-Reddington-Secret": SECRET},
                "the secret as bearer": {"Authorization": "Bearer " + SECRET},
            }
            for name, headers in wrong.items():
                answer = send(base, "p166-stripe", body=body, headers=headers)
                check(answer["status"] == 401, (name, answer))
            # A good signature goes with its body only.
            for other in (body + b" ", body.replace(b"evt_1", b"evt_2"), b""):
                check(not let_in(base, "p166-stripe", other, stripe(body)), other)
            runs = call(base, "/api/workflows/p166-stripe/runs")
            check(len(runs) == 4, len(runs))
            events = call(base, f"/api/triggers/{hook['id']}/events")
            check(sum(1 for event in events if event.get("status") == "rejected") >= 20, len(events))

            # --- The Slack form ---
            hooked(base, "slack", {"auth": "signature", "signature_time": "slack"})
            form = b"token=x&team_id=T1&command=%2Fdeploy&text=caf%C3%A9"
            good = slack(form)
            answer = send(base, "p166-slack", body=form, headers={**good, "Content-Type": "application/x-www-form-urlencoded"})
            check(answer["status"] == 200, answer)
            got = step(wait_run(base, answer["json"]["run_id"]), "start")["output"]
            check(SLACK.lower() not in got["webhook"]["headers"] and good[SLACK][3:] not in json.dumps(got), got)
            check(let_in(base, "p166-slack", form, slack(form, now - 240)))
            for at in (now - 400, now - 86_400, now + 400):
                check(not let_in(base, "p166-slack", form, slack(form, at)), at)
            at = int(time.time())
            wrong = {
                "no time header": {SLACK: slack(form)[SLACK]},
                "no signature": {SLACK_TIME: str(at)},
                "without its prefix": {SLACK_TIME: str(at), SLACK: mac(f"v0:{at}:", form)},
                "another prefix": {SLACK_TIME: str(at), SLACK: "v1=" + mac(f"v0:{at}:", form)},
                "the time changed": {SLACK_TIME: str(at), SLACK: slack(form, now - 3_600)[SLACK]},
                "the Stripe form": stripe(form),
                "another key": slack(form, key=OLD),
            }
            for name, headers in wrong.items():
                check(send(base, "p166-slack", body=form, headers=headers)["status"] == 401, name)
            check(not let_in(base, "p166-slack", form + b"&x=1", slack(form)))

            # Within the five minutes, a call sent again as it was is let in again (see the limits).
            again = stripe(body)
            check(let_in(base, "p166-stripe", body, again) and let_in(base, "p166-stripe", body, again))

            # A trigger whose callers sign the body alone is as it was, and takes neither form.
            hooked(base, "body", {"auth": "signature"})
            check(let_in(base, "p166-body", body, {"X-Hub-Signature-256": "sha256=" + mac("", body)}))
            check(not let_in(base, "p166-body", body, stripe(body)))
            check(not let_in(base, "p166-body", body, slack(body)))

            listed = json.dumps([call(base, "/api/triggers"), call(base, "/api/workflows/p166-stripe"), call(base, "/api/workflows/p166-slack")])
            check('"signature_time": "stripe"' in listed and '"signature_time": "slack"' in listed, listed[:400])
            check(SECRET not in listed and OLD not in listed and SECRET_ENV in listed)
        stored = b"".join(path.read_bytes() for path in Path(tmp).iterdir() if path.name.startswith("phase166.sqlite"))
        check(SECRET.encode() not in stored, "the signing secret was stored")
        check(again[STRIPE].split("v1=")[1].encode() not in stored and good[SLACK][3:].encode() not in stored, "a signature was stored")
    print(json.dumps({"studio_phase166_signed_time": "passed", "checks": CHECKS}))


if __name__ == "__main__":
    sys.exit(main())
