"""Phase 171: copies, hidden copies and a reply address on an e-mail notify node,
and n8n's Send Email node converted into one.

Through the real server and mail servers of this test (the stand-ins of the
Phase 158 smoke). Checked here: who the mail server is asked to deliver to,
what the message says and does not say (a hidden copy is named nowhere in
it), one copy for an address named twice, ten addresses at most in all, one
refused address and nobody gets the message, what a run's input cannot add,
what is refused when saved, that a node without the new fields sends what
it sent before, and a converted Send Email node that is shown and not sent.
Also that a hidden copy's address reaches no caller: not in a published
workflow's answer (`/api/run`, `/v1/chat/completions`, `/v1/responses`, as
JSON and as a stream), a webhook's, a calling workflow's or a run view, with
a message sent and with one only shown; it is kept in the notification.

No real mail server and no n8n were used.
"""
import http.client
import json
import os
import sqlite3
import sys
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.parse import urlsplit

from server_harness import launch, test_binary
from studio_phase25_api_smoke import call
from studio_phase154_http_form_body_smoke import run, save
from studio_phase158_notify_email_smoke import SENDER, Box, failed, mailed, mailer, never_prepared, read, text_of

CHECKS = 0
RELAY = "P171_RELAY"
# A copy everyone sees and a hidden one, of the workflows a caller from outside is answered by.
SEEN = "seen-copy@example.net"
HIDDEN = "hidden-copy@example.net"
# Where a workflow is kept as it was written, with the addresses its author typed.
WRITTEN = {"revisions", "workflow_versions", "trigger_registrations"}
INPUT = {"order": 7, "email": "client@example.org", "name": "João", "copy": "team@example.com",
         "help": "help@example.com"}


def check(condition, detail=None):
    global CHECKS
    CHECKS += 1
    assert condition, detail


def with_copies(base, relay):
    """Each address gets one copy; a hidden copy is given to the server and written nowhere."""
    view, step = mailed(base, "p171-copies", RELAY, payload=INPUT,
                        email_cc="boss@example.com; {{input.copy}}, OPS@example.com",
                        email_bcc="audit@example.com, Boss@example.com, {{input.email}}",
                        email_reply_to="{{input.help}}")
    check(view["state"] == "succeeded", view)
    out = step["output"]
    check((out["status"], out["delivery_mode"], out["response_status"]) == ("delivered", "live", 250), out)
    shown = out["payload"]
    check(shown["to"] == ["ops@example.com", "client@example.org"], shown)
    # Named in `To`, `ops` is not given a second copy; named in `Cc`, `boss` is not given a hidden one.
    check(shown["cc"] == ["boss@example.com", "team@example.com"], shown)
    # What the node hands on names everyone but the hidden copy.
    check("bcc" not in shown and shown["reply_to"] == "help@example.com", shown)
    check("audit@example.com" not in json.dumps(view), "a hidden copy is named in what the run shows")
    [talk] = relay.talks
    check(talk["from"] == SENDER, talk["from"])
    check(talk["to"] == ["ops@example.com", "client@example.org", "boss@example.com", "team@example.com",
                         "audit@example.com"], talk["to"])
    message = read(talk)
    check(message["To"] == "ops@example.com, client@example.org", message["To"])
    check(message["Cc"] == "boss@example.com, team@example.com", message["Cc"])
    check(message["Reply-To"] == "help@example.com", message["Reply-To"])
    # The hidden copy: delivered to, and in no line of what was sent.
    check("Bcc" not in message and b"audit@example.com" not in talk["data"], talk["data"])
    check(message["Subject"] == "Order 7 ✓ paid" and message["From"] == SENDER, message.items())
    check(text_of(message) == "Olá João,\n.a line that starts with a dot\nTotal: 12,50 €\n", message.get_content())
    check(message["Message-ID"].startswith(f"<reddington.{view['id']}.mail.") and message["Auto-Submitted"] == "auto-generated")
    # The notification keeps everyone it went to, the hidden copy too: its record is where that is read.
    listed = call(base, "/api/notifications?channel=email")["notifications"]
    check(listed[0]["run_id"] == view["id"] and listed[0]["status"] == "delivered", listed[0])
    check(listed[0]["payload"]["bcc"] == ["audit@example.com"] and listed[0]["payload"]["to"] == shown["to"], listed[0])


def as_before(base, relay):
    """A node without the new fields, and one whose lines come out empty, send what was sent before."""
    before = len(relay.talks)
    view, _ = mailed(base, "p171-plain", RELAY, payload=INPUT)
    check(view["state"] == "succeeded", view)
    plain = relay.talks[-1]
    view, step = mailed(base, "p171-empty", RELAY, payload=INPUT, email_cc="{{input.nobody}}",
                        email_bcc=" {{input.nobody}} ; ", email_reply_to="{{input.nobody}}")
    check(view["state"] == "succeeded", view)
    empty = relay.talks[-1]
    check(len(relay.talks) == before + 2)
    for talk in (plain, empty):
        message = read(talk)
        check(talk["to"] == ["ops@example.com", "client@example.org"], talk["to"])
        check(all(name not in message for name in ("Cc", "Bcc", "Reply-To")), message.items())
        check(sorted(message.keys()) == sorted(["From", "To", "Subject", "Date", "Message-ID", "Auto-Submitted",
                                                "Content-Type", "Content-Transfer-Encoding", "MIME-Version"]), message.keys())
    check(all(name not in step["output"]["payload"] for name in ("cc", "bcc", "reply_to")), step["output"]["payload"])
    # The stored document of a node without the fields does not gain them.
    stored = call(base, "/api/workflows/p171-plain")["workflow"]["nodes"][1]["notify"]
    check(all(not name.startswith(("email_cc", "email_bcc", "email_reply")) for name in stored), stored)


def all_or_nobody(base, picky, relay):
    """One address the server refuses, wherever it is named, and nobody gets the message."""
    for n, field in enumerate(("email_cc", "email_bcc")):
        view, step = mailed(base, f"p171-picky-{n}", "P171_PICKY", payload=INPUT,
                            **{field: "first@example.com, gone@example.com, late@example.com"})
        failed(base, view, step, "refused a recipient", "nothing was sent", "(SMTP 550)")
        talk = picky.talks[-1]
        check(talk["data"] is None and talk["to"] == ["ops@example.com", "client@example.org", "first@example.com"], talk)
    before = len(relay.talks)
    # What the input put into a line must be addresses; what was written is not repeated.
    said = never_prepared(base, "p171-not-one", RELAY, "email_cc holds something that is not a plain address",
                          payload={**INPUT, "copy": "Team <team@example.com>"}, email_cc="{{input.copy}}")
    check("Team" not in said, said)
    said = never_prepared(base, "p171-inject", RELAY, "email_bcc holds something that is not a plain address",
                          payload={**INPUT, "copy": "a@example.com\r\nBcc: thief@example.com"}, email_bcc="{{input.copy}}")
    check("thief" not in said, said)
    never_prepared(base, "p171-two", RELAY, "email_reply_to is not one plain address",
                   payload={**INPUT, "help": "a@example.com, b@example.com"}, email_reply_to="{{input.help}}")
    never_prepared(base, "p171-reply-inject", RELAY, "email_reply_to is not one plain address",
                   payload={**INPUT, "help": "a@example.com\r\nBcc: thief@example.com"}, email_reply_to="{{input.help}}")
    # Ten in all: two in `To`, four copies and five hidden ones are eleven.
    cc = ", ".join(f"c{n}@example.com" for n in range(4))
    never_prepared(base, "p171-eleven", RELAY, "together name more than 10 addresses", payload=INPUT,
                   email_cc=cc, email_bcc=", ".join(f"b{n}@example.com" for n in range(5)))
    check(len(relay.talks) == before, "a refused message reached the relay")
    # Four copies and four hidden ones are ten: sent, to each once.
    view, _ = mailed(base, "p171-ten", RELAY, payload=INPUT, email_cc=cc,
                     email_bcc=", ".join(f"b{n}@example.com" for n in range(4)))
    check(view["state"] == "succeeded" and len(relay.talks[-1]["to"]) == 10 == len(set(relay.talks[-1]["to"])), relay.talks[-1])


def shown_not_sent(base, relay):
    before = len(relay.talks)
    more = {"email_cc": "boss@example.com", "email_bcc": "audit@example.com", "email_reply_to": "help@example.com"}
    view, step = mailed(base, "p171-dry", RELAY, payload=INPUT, dry_run=True, **more)
    out = step["output"]
    check(view["state"] == "succeeded" and (out["status"], out["delivery_mode"]) == ("dry_run", "dry_run"), out)
    check(out["payload"] == {"channel": "email", "from": SENDER, "to": ["ops@example.com", "client@example.org"],
                             "cc": ["boss@example.com"], "reply_to": "help@example.com",
                             "subject": "Order 7 ✓ paid", "severity": "success",
                             "text": "Olá João,\n.a line that starts with a dot\nTotal: 12,50 €"}, out["payload"])
    # The editor's test: a preview, and then one message.
    body = {"channel": "email", "title": "Hello {{input.name}}", "message": "Hi.", "email_from": SENDER,
            "email_to": "{{input.email}}", "email_cc": "{{input.copy}}", "email_bcc": "audit@example.com",
            "email_reply_to": "{{input.help}}", "dry_run": True, "input": INPUT}
    preview = call(base, "/api/nodes/notify/test", method="POST", payload=body)
    check(preview["ok"] and preview["status"] == "dry_run", preview)
    check((preview["payload"]["cc"], preview["payload"]["bcc"], preview["payload"]["reply_to"])
          == (["team@example.com"], ["audit@example.com"], "help@example.com"), preview["payload"])
    check(len(relay.talks) == before, "a preview reached the mail server")
    live = call(base, "/api/nodes/notify/test", method="POST", payload={**body, "dry_run": False, "smtp_url_env": RELAY})
    check(live["ok"] and live["status"] == "delivered", live)
    talk = relay.talks[-1]
    check(len(relay.talks) == before + 1 and talk["to"] == ["client@example.org", "team@example.com", "audit@example.com"], talk)
    check(read(talk)["Cc"] == "team@example.com" and b"audit@" not in talk["data"])


def answered(base, path, body, headers=None):
    """One POST read to its end, a stream too: (status, everything that was answered)."""
    target = urlsplit(base)
    connection = http.client.HTTPConnection(target.hostname, target.port, timeout=60)
    try:
        connection.request("POST", path, json.dumps(body).encode(), {"Content-Type": "application/json", **(headers or {})})
        response = connection.getresponse()
        return response.status, response.read().decode()
    finally:
        connection.close()


def a_hidden_copy_reaches_no_caller(base, relay, database):
    """Whoever calls a published workflow, a webhook or a workflow that calls this one is answered
    with what the last node hands on. Here that is the notify node's own `payload`, kept by a node
    that offers no text: the copy everyone sees is in the answer, the hidden one in none."""
    keep = {"id": "zz", "kind": "transform", "transform": {"operation": "pick", "keys": ["payload", "status"]}}
    asked = 0
    for slug, dry in (("p171-open-dry", True), ("p171-open-live", False)):
        flow = mailer(slug, RELAY, to="client@example.org", dry_run=dry, email_cc=SEEN, email_bcc=HIDDEN)
        flow["nodes"].append(keep)
        flow["edges"].append({"from": "mail", "from_port": "main", "to": "zz", "to_port": "main"})
        save(base, flow)
        call(base, f"/api/workflows/{slug}/publish", method="POST", status=201,
             payload={"slug": slug, "title": slug, "mode": "chat"})
        model = f"reddington/{slug}"
        calls = [
            (f"/api/run/{slug}", INPUT, None),
            (f"/api/run/{slug}", INPUT, {"Accept": "text/event-stream"}),
            ("/v1/chat/completions", {"model": model, "messages": [{"role": "user", "content": "hello"}]}, None),
            ("/v1/chat/completions", {"model": model, "stream": True,
                                      "messages": [{"role": "user", "content": "hello"}]}, None),
            ("/v1/responses", {"model": model, "input": "hello"}, None),
            ("/v1/responses", {"model": model, "input": "hello", "stream": True}, None),
        ]
        before = len(relay.talks)
        for path, body, headers in calls:
            status, text = answered(base, path, body, headers)
            check(status == 200, (path, status, text[:300]))
            # The answer is the node's payload: the copy everyone sees is in it.
            check(SEEN in text and "client@example.org" in text, (slug, path, text[:600]))
            check(HIDDEN not in text and "bcc" not in text.lower(), (slug, path, text[:900]))
            asked += 1
        talks = relay.talks[before:]
        if dry:
            check(not talks, "a message shown and not sent reached the mail server")
        else:
            # Sent each time, and the hidden copy was delivered to each time.
            check(len(talks) == len(calls), len(talks))
            check(all(talk["to"] == ["client@example.org", SEEN, HIDDEN] for talk in talks), [talk["to"] for talk in talks])
            check(all(HIDDEN.encode() not in talk["data"] for talk in talks))
    # A webhook that answers with how its run went.
    hook = mailer("p171-hook", RELAY, to="client@example.org", dry_run=True, email_cc=SEEN, email_bcc=HIDDEN)
    hook["nodes"][0]["trigger"] = {"trigger_type": "webhook", "path": "p171-hook", "method": "POST",
                                   "response_mode": "run_summary"}
    hook["schema_version"] = 30
    hook["nodes"].append(keep)
    hook["edges"].append({"from": "mail", "from_port": "main", "to": "zz", "to_port": "main"})
    save(base, hook)
    synced = call(base, "/api/triggers/sync", method="POST", payload={"workflow_id": "p171-hook", "workflow": hook})
    check(synced["triggers"], synced)
    status, text = answered(base, "/api/webhooks/p171-hook", INPUT)
    check(status == 200 and SEEN in text, (status, text[:600]))
    check(HIDDEN not in text and "bcc" not in text.lower(), text[:900])
    # A workflow that calls this one gets no more than a caller does.
    parent = {"schema_version": 26, "id": "p171-parent", "name": "p171-parent", "permission_mode": "full_access",
              "nodes": [{"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
                        {"id": "call", "kind": "subworkflow", "subworkflow": {"workflow_id": "p171-open-dry", "max_depth": 2}}],
              "edges": [{"from": "start", "from_port": "main", "to": "call", "to_port": "main"}]}
    save(base, parent)
    view = run(base, "p171-parent", INPUT)
    check(view["state"] == "succeeded" and SEEN in json.dumps(view), view)
    check(HIDDEN not in json.dumps(view), "a hidden copy is named in the run of a workflow that called this one")
    # Signed in, every run of these workflows shows the same: the hidden copy is in no step.
    ours = []
    for workflow_id in ("p171-open-dry", "p171-open-live", "p171-hook"):
        listed = call(base, f"/api/workflows/{workflow_id}/runs")
        ours += listed["runs"] if isinstance(listed, dict) else listed
    check(len(ours) >= asked + 1, (len(ours), asked))
    for item in ours:
        whole = json.dumps(call(base, f"/api/runs/{item.get('run_id', item.get('id'))}"))
        check(SEEN in whole and HIDDEN not in whole, (item, whole[:600]))
    # It is kept where a delivery is recorded, for each message: the notification.
    listed = call(base, "/api/notifications?channel=email&limit=80")["notifications"]
    kept = [item for item in listed if HIDDEN in json.dumps(item)]
    check(len(kept) >= asked + 1 and all(item["payload"]["bcc"] == [HIDDEN] for item in kept), len(kept))
    # In the database it is in the workflow as written and in the notifications, and nowhere else.
    with sqlite3.connect(database) as connection:
        tables = [name for (name,) in connection.execute("SELECT name FROM sqlite_master WHERE type='table'")]
        holding = set()
        for table in tables:
            try:
                rows = connection.execute(f'SELECT * FROM "{table}"').fetchall()
            except sqlite3.DatabaseError:
                continue
            if any(HIDDEN in str(row) for row in rows):
                holding.add(table)
    # Not in a step, an event, a recorded call of a published workflow or of a webhook, or a stored answer.
    check(holding == WRITTEN | {"notifications"}, holding)


def refused_when_saved(base):
    secret = "sk-" + "a1B2" * 8
    for change, word in [
        ({"email_cc": ""}, "email_cc is empty, too large"),
        ({"email_bcc": "x" * 513}, "email_bcc is empty, too large"),
        ({"email_reply_to": "a@example.com\r\nBcc: x@example.com"}, "email_reply_to is empty, too large"),
        ({"email_cc": f"{secret}@example.com"}, "email_cc is empty, too large, or contains secret material"),
        ({"email_reply": "a@example.com"}, "email_reply"),
    ]:
        workflow = mailer("p171-bad", RELAY)
        workflow["nodes"][1]["notify"].update(change)
        refusal = call(base, "/api/workflows", method="POST", status=(400, 422),
                       payload={"workflow": workflow, "expected_revision": None})
        said = refusal if isinstance(refusal, dict) else {"message": refusal[0].decode(errors="replace")}
        check(word in json.dumps(said), (change, said))
        check(secret not in json.dumps(said), said)


SEND_EMAIL = {
    "name": "Mail the client", "nodes": [
        {"name": "Start", "type": "n8n-nodes-base.manualTrigger", "typeVersion": 1, "position": [0, 0], "parameters": {}},
        {"name": "Tell the client", "type": "n8n-nodes-base.emailSend", "typeVersion": 2.1, "position": [200, 0],
         "credentials": {"smtp": {"id": "9", "name": "Shop mail account"}},
         "parameters": {"fromEmail": "Shop <shop@example.com>", "toEmail": "=ops@example.com, {{ $json.email }}",
                        "subject": "=Order {{ $json.order }} paid", "emailFormat": "both",
                        "text": "=Hello {{ $json.name }}, your order is paid.", "html": "<b>paid</b>",
                        "options": {"ccEmail": "Ana Boss <boss@example.com>", "bccEmail": "audit@example.com",
                                    "replyTo": "help@example.com", "attachments": "invoice"}}}],
    "connections": {"Start": {"main": [[{"node": "Tell the client", "type": "main", "index": 0}]]}},
}


def converted(base, relay):
    """n8n's Send Email node becomes a notify node that shows its message until the server is named."""
    before = len(relay.talks)
    preview = call(base, "/api/integrations/n8n/convert", method="POST", payload={"workflow": SEND_EMAIL})
    check(preview["report"]["valid"] is True, preview["report"])
    [node] = [item for item in preview["workflow"]["nodes"] if item["kind"] == "notify"]
    check(node["notify"] == {
        "channel": "email", "severity": "info", "dry_run": True, "smtp_url_env": "N8N_SMTP_URL",
        "email_from": "shop@example.com", "email_to": "ops@example.com, {{input.email}}",
        "email_cc": "boss@example.com", "email_bcc": "audit@example.com", "email_reply_to": "help@example.com",
        "title": "Order {{input.order}} paid", "message": "Hello {{input.name}}, your order is paid."}, node)
    said = json.dumps(preview["report"]["pending"])
    for part in ("set the variable N8N_SMTP_URL", "shown and not sent", "HTML form of the message is not converted",
                 "attachments are not converted", "names written beside addresses"):
        check(part in said, (part, said))
    # Nothing of the account is carried, not even its name.
    check("Shop mail account" not in json.dumps(preview["workflow"]), preview["workflow"])
    saved = call(base, "/api/integrations/n8n/convert", method="POST",
                 payload={"workflow": SEND_EMAIL, "save": True, "workflow_id": "p171-from-n8n"})
    check(saved["saved"]["workflow_id"] == "p171-from-n8n", saved.get("saved"))
    stored = call(base, "/api/workflows/p171-from-n8n")["workflow"]
    # Out of plan mode, as its author would after reading the report: the message is still only shown.
    stored["permission_mode"] = "full_access"
    call(base, "/api/workflows", method="POST", status=201, payload={"workflow": stored, "expected_revision": 1})
    view = run(base, "p171-from-n8n", INPUT)
    check(view["state"] == "succeeded", view)
    [step] = [item for item in view["steps"] if item["node_id"] == node["id"]]
    out = step["output"]
    check((out["status"], out["delivery_mode"]) == ("dry_run", "dry_run"), out)
    check(out["payload"]["to"] == ["ops@example.com", "client@example.org"] and out["payload"]["cc"] == ["boss@example.com"]
          and out["payload"]["subject"] == "Order 7 paid" and out["payload"]["text"] == "Hello João, your order is paid.", out["payload"])
    check(len(relay.talks) == before, "a converted node sent a message")


def main():
    with TemporaryDirectory() as folder:
        relay = Box()
        picky = Box(refused={"gone@example.com"})
        os.environ.update({
            RELAY: relay.url("smtp", account=False, options="?tls=none"),
            "P171_PICKY": picky.url("smtp", account=False, options="?tls=none"),
        })
        os.environ.pop("N8N_SMTP_URL", None)
        database = Path(folder) / "p171.db"
        with launch(test_binary(), database) as base:
            with_copies(base, relay)
            as_before(base, relay)
            all_or_nobody(base, picky, relay)
            shown_not_sent(base, relay)
            a_hidden_copy_reaches_no_caller(base, relay, database)
            refused_when_saved(base)
            converted(base, relay)
            received = sum(1 for talk in relay.talks if talk["data"] is not None)
        with sqlite3.connect(database) as connection:
            check(connection.execute("PRAGMA user_version").fetchone()[0] == 73)
        # The server's address is in no file of the database: only the variable's name is.
        for name in (database, Path(str(database) + "-wal")):
            if name.exists():
                check(os.environ[RELAY].encode() not in name.read_bytes(), name.name)
    print(json.dumps({"studio_phase171_email_copies": "passed", "checks": CHECKS, "messages_received": received}))


if __name__ == "__main__":
    sys.exit(main())
