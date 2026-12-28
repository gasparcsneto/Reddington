"""The `email` channel of a notify node, through the real server and mail servers of this test.

Checked here: a message is handed over on TLS from the first byte and on
STARTTLS, with the account of the URL, to the addresses of the node and of
the run's input, and reads on the other side as it was written; a server
that offers no STARTTLS, or shows a certificate nobody vouches for, gets
neither the account nor the message; a relay named with `?tls=none` is
written to in the clear; one refused address and nobody gets the message;
what the title holds cannot add a header; a dry run and the editor's test
send nothing; what is refused at save; that neither the URL nor the
password is in an answer, a run, the notifications or the database file;
and that a database whose notifications table was made before this change
is opened with its rows kept and its version unchanged.

The mail servers here speak just enough SMTP for that. No real mail server
was used.
"""
import base64
import email
import email.policy
import json
import os
import socket
import socketserver
import sqlite3
import ssl
import subprocess
import sys
import threading
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.parse import quote

from server_harness import launch, test_binary
from studio_phase25_api_smoke import call
from studio_phase154_http_form_body_smoke import run, save

USER = "mailer@example.com"
# Built here, so that no line of this file looks like a stored password.
PASSWORD = "p@ss:w/rd " + "7" * 6
SENDER = "shop@example.com"


class Mail(socketserver.StreamRequestHandler):
    """One conversation. What was said, and whether TLS was on when it was said, is kept."""

    def say(self, line):
        self.wfile.write(line.encode() + b"\r\n")
        self.wfile.flush()

    def handle(self):
        box = self.server
        talk = {"tls": box.implicit, "said": [], "auth": None, "from": None, "to": [], "data": None}
        box.talks.append(talk)
        try:
            self.say("220 test mail server")
            while True:
                line = self.rfile.readline()
                if not line:
                    return
                text = line.decode("utf-8", "replace").rstrip("\r\n")
                verb = text.split(" ", 1)[0].upper()
                talk["said"].append((verb, talk["tls"]))
                if verb == "EHLO":
                    offers = ["test"]
                    if box.starttls and not talk["tls"]:
                        offers.append("STARTTLS")
                    if box.accounts is not None:
                        offers.append("AUTH PLAIN LOGIN")
                    for n, offer in enumerate(offers):
                        self.say(("250 " if n == len(offers) - 1 else "250-") + offer)
                elif verb == "STARTTLS" and box.starttls and not talk["tls"]:
                    self.say("220 go ahead")
                    self.connection = box.context.wrap_socket(self.connection, server_side=True)
                    self.rfile = self.connection.makefile("rb")
                    self.wfile = self.connection.makefile("wb", 0)
                    talk["tls"] = True
                elif verb == "AUTH" and box.accounts is not None and text.upper().startswith("AUTH PLAIN "):
                    _, user, password = base64.b64decode(text.split(" ", 2)[2]).decode().split("\0")
                    talk["auth"] = (user, password)
                    self.say("235 welcome" if box.accounts.get(user) == password else "535 no")
                elif verb == "MAIL":
                    talk["from"] = text[text.index("<") + 1:text.index(">")]
                    self.say("250 ok")
                elif verb == "RCPT":
                    address = text[text.index("<") + 1:text.index(">")]
                    if address in box.refused:
                        self.say("550 no such user")
                    else:
                        talk["to"].append(address)
                        self.say("250 ok")
                elif verb == "DATA":
                    self.say("354 go on")
                    lines = []
                    while (part := self.rfile.readline()) not in (b".\r\n", b""):
                        lines.append(part[1:] if part.startswith(b".") else part)
                    talk["data"] = b"".join(lines)
                    self.say("250 queued")
                elif verb in ("RSET", "NOOP"):
                    self.say("250 ok")
                elif verb == "QUIT":
                    self.say("221 bye")
                    return
                else:
                    self.say("502 not here")
        except (OSError, ValueError):
            # A caller who would not go on (a certificate it does not accept) just leaves.
            return


class Box(socketserver.ThreadingTCPServer):
    allow_reuse_address = True
    daemon_threads = True

    def __init__(self, *, context=None, implicit=False, starttls=False, accounts=None, refused=()):
        self.context, self.implicit, self.starttls = context, implicit, starttls
        self.accounts, self.refused, self.talks = accounts, set(refused), []
        super().__init__(("127.0.0.1", 0), Mail)
        threading.Thread(target=self.serve_forever, daemon=True).start()

    def get_request(self):
        connection, address = super().get_request()
        if self.implicit:
            connection.settimeout(10)
            try:
                connection = self.context.wrap_socket(connection, server_side=True)
            except OSError:
                # The caller hung up during the handshake: the talk that never was is still counted.
                self.talks.append({"tls": False, "said": [], "auth": None, "from": None, "to": [], "data": None})
                raise
        return connection, address

    @property
    def port(self):
        return self.server_address[1]

    def url(self, scheme, *, account=True, options=""):
        who = f"{quote(USER, safe='')}:{quote(PASSWORD, safe='')}@" if account else ""
        return f"{scheme}://{who}127.0.0.1:{self.port}{options}"


def certificate(folder, name):
    """A key and a certificate for 127.0.0.1 that only this test vouches for."""
    key, cert = Path(folder) / f"{name}.key", Path(folder) / f"{name}.pem"
    subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", str(key), "-out", str(cert),
                    "-days", "2", "-subj", "/CN=127.0.0.1", "-addext", "subjectAltName=IP:127.0.0.1"],
                   check=True, capture_output=True)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(cert, key)
    return context, cert


def mailer(workflow_id, env, *, to="ops@example.com, {{input.email}}", title="Order {{input.order}} ✓ paid",
           message="Olá {{input.name}},\n.a line that starts with a dot\nTotal: 12,50 €", **more):
    notify = {"channel": "email", "title": title, "message": message, "severity": "success",
              "smtp_url_env": env, "email_from": SENDER, "email_to": to, "dry_run": False, **more}
    return {"schema_version": 26, "id": workflow_id, "name": workflow_id, "permission_mode": "full_access",
            "nodes": [{"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
                      {"id": "mail", "kind": "notify", "retry": {"max_retries": 0, "backoff_ms": 10}, "notify": notify}],
            "edges": [{"from": "start", "from_port": "main", "to": "mail", "to_port": "main"}]}


def mailed(base, workflow_id, env, payload=None, **more):
    save(base, mailer(workflow_id, env, **more))
    view = run(base, workflow_id, payload or {"order": 7, "email": "client@example.org", "name": "João"})
    return view, next(item for item in view["steps"] if item["node_id"] == "mail")


def failed(base, view, step, *words):
    """The run did not succeed, and its notification says why (a message that could not be handed over)."""
    assert view["state"] != "succeeded" and step["state"] != "succeeded", view
    listed = call(base, "/api/notifications?channel=email&limit=80")["notifications"]
    [record] = [item for item in listed if item["run_id"] == view["id"]]
    assert record["status"] == "failed" and record["delivery_mode"] == "live", record
    for word in words:
        assert word in record["error_message"], (word, record)
    return record


def never_prepared(base, workflow_id, env, *words, payload=None, **more):
    """Refused before anything is sent: the run fails, and the editor's test says why."""
    view, step = mailed(base, workflow_id, env, payload=payload, **more)
    assert view["state"] != "succeeded" and step["state"] != "succeeded", view
    binding = mailer(workflow_id, env, **more)["nodes"][1]["notify"]
    answer = call(base, "/api/nodes/notify/test", method="POST",
                  payload={**binding, "input": payload or {"order": 7, "email": "client@example.org", "name": "João"}})
    assert answer["ok"] is False and answer["status"] == "failed", answer
    for word in words:
        assert word in answer["error"], (word, answer)
    return answer["error"]


def read(talk):
    return email.message_from_bytes(talk["data"], policy=email.policy.default)


def text_of(message):
    """The text as written: mail travels with CRLF line ends."""
    return message.get_content().replace("\r\n", "\n")


def delivered_over_tls(base, box):
    view, step = mailed(base, "p158-tls", "P158_TLS")
    assert view["state"] == "succeeded", view
    out = step["output"]
    assert (out["channel"], out["status"], out["delivery_mode"], out["response_status"]) == ("email", "delivered", "live", 250), out
    assert out["payload"]["from"] == SENDER and out["payload"]["to"] == ["ops@example.com", "client@example.org"], out
    [talk] = box.talks
    # On TLS from the first byte, with the account of the URL (its escapes undone).
    assert talk["tls"] and talk["auth"] == (USER, PASSWORD), talk["auth"]
    assert talk["from"] == SENDER and talk["to"] == ["ops@example.com", "client@example.org"], talk
    # It reads on the other side as it was written.
    message = read(talk)
    assert message["Subject"] == "Order 7 ✓ paid" and message["From"] == SENDER, message.items()
    assert message["To"] == "ops@example.com, client@example.org", message["To"]
    assert text_of(message) == "Olá João,\n.a line that starts with a dot\nTotal: 12,50 €\n", message.get_content()
    assert message["Date"] and message["Message-ID"].endswith("@example.com>") and message["Auto-Submitted"] == "auto-generated"
    assert message.get_content_type() == "text/plain" and "Bcc" not in message
    # It is in the notifications, as delivered.
    listed = call(base, "/api/notifications?channel=email")["notifications"]
    assert listed[0]["channel"] == "email" and listed[0]["status"] == "delivered", listed[0]
    return 1


def over_starttls(base, box):
    view, step = mailed(base, "p158-starttls", "P158_STARTTLS")
    assert view["state"] == "succeeded" and step["output"]["response_status"] == 250, view
    [talk] = box.talks
    verbs = [verb for verb, _ in talk["said"]]
    assert verbs[:3] == ["EHLO", "STARTTLS", "EHLO"], verbs
    # Nothing but the greeting went in the clear: the account and the message are behind TLS.
    assert all(secure for verb, secure in talk["said"] if verb in ("AUTH", "MAIL", "RCPT", "DATA")), talk["said"]
    assert talk["auth"] == (USER, PASSWORD) and read(talk)["Subject"] == "Order 7 ✓ paid"
    return 1


def nothing_in_the_clear(base, no_tls, stranger_tls, stranger_starttls):
    # A server that offers no STARTTLS: neither the account nor the message is sent.
    view, step = mailed(base, "p158-no-tls", "P158_NO_TLS")
    failed(base, view, step, "does not offer STARTTLS", "nothing was sent")
    [talk] = no_tls.talks
    assert [verb for verb, _ in talk["said"] if verb not in ("EHLO", "QUIT")] == [] and talk["auth"] is None, talk
    # A certificate nobody vouches for, on both kinds of TLS.
    view, step = mailed(base, "p158-stranger", "P158_STRANGER_TLS")
    failed(base, view, step, "certificate was not accepted")
    assert all(talk["said"] == [] for talk in stranger_tls.talks), stranger_tls.talks
    view, step = mailed(base, "p158-stranger-start", "P158_STRANGER_STARTTLS")
    record = failed(base, view, step, "certificate was not accepted")
    [talk] = stranger_starttls.talks
    assert talk["auth"] is None and talk["from"] is None and talk["data"] is None, talk
    # The record shows what would have gone and to whom, and nothing of the URL.
    assert record["payload"]["to"] == ["ops@example.com", "client@example.org"] and "response_status" not in record, record
    return 3


def a_plain_relay(base, relay, relay_with_accounts):
    # Named with `?tls=none` and no account: written to in the clear, no sign-in.
    view, step = mailed(base, "p158-relay", "P158_RELAY")
    assert view["state"] == "succeeded", view
    [talk] = relay.talks
    assert not talk["tls"] and talk["auth"] is None and talk["to"] == ["ops@example.com", "client@example.org"], talk
    # With an account, the operator's choice: signed in, in the clear.
    view, step = mailed(base, "p158-relay-auth", "P158_RELAY_AUTH")
    assert view["state"] == "succeeded", view
    assert relay_with_accounts.talks[-1]["auth"] == (USER, PASSWORD)
    # An account for a server that takes none.
    view, step = mailed(base, "p158-relay-no-auth", "P158_RELAY_NO_AUTH")
    failed(base, view, step, "takes no sign-in")
    assert relay.talks[-1]["from"] is None
    return 3


def refused(base, box, relay, picky):
    before = len(relay.talks)
    # A wrong password: no message.
    view, step = mailed(base, "p158-wrong", "P158_WRONG")
    failed(base, view, step, "refused the sign-in")
    assert box.talks[-1]["auth"][0] == USER and box.talks[-1]["from"] is None, box.talks[-1]
    # One address the server refuses, and nobody gets the message.
    view, step = mailed(base, "p158-picky", "P158_PICKY", to="ops@example.com, gone@example.com, late@example.com")
    failed(base, view, step, "refused a recipient", "nothing was sent", "(SMTP 550)")
    [talk] = picky.talks
    assert talk["to"] == ["ops@example.com"] and talk["data"] is None, talk
    assert [verb for verb, _ in talk["said"]].count("RCPT") == 2, talk["said"]
    # Nobody listening, and a URL with an option that is not known.
    view, step = mailed(base, "p158-dead", "P158_DEAD")
    failed(base, view, step, "could not be reached")
    view, step = mailed(base, "p158-odd", "P158_ODD")
    failed(base, view, step, "is not smtp://[user:password@]host")
    # A variable that holds no mail server, and one that is not set.
    never_prepared(base, "p158-web", "P158_WEB", "must be smtp:// or smtps://")
    never_prepared(base, "p158-unset", "P158_UNSET", "P158_UNSET is not set in the environment")
    # What the input put into the addresses must be addresses, and at most ten.
    said = never_prepared(base, "p158-not-one", "P158_RELAY", "not a plain address",
                          payload={"order": 1, "email": "Client <c@example.org>", "name": "x"})
    assert "Client" not in said, said
    never_prepared(base, "p158-many", "P158_RELAY", "more than 10 addresses",
                   to=", ".join(f"n{n}@example.com" for n in range(11)))
    assert len(relay.talks) == before, "a refused message reached the relay"
    # What the input put into the title cannot add a header or an address.
    view, step = mailed(base, "p158-inject", "P158_RELAY",
                        payload={"order": "7\r\nBcc: thief@example.com\r\n\r\nbody", "email": "client@example.org", "name": "x"})
    assert view["state"] == "succeeded", view
    talk = relay.talks[-1]
    message = read(talk)
    assert "Bcc" not in message and talk["to"] == ["ops@example.com", "client@example.org"], (message.items(), talk["to"])
    assert message["Subject"].startswith("Order 7  Bcc: thief@example.com") and "\n" not in message["Subject"], message["Subject"]
    assert text_of(message) == "Olá x,\n.a line that starts with a dot\nTotal: 12,50 €\n", message.get_content()
    return 9


def shown_not_sent(base, relay):
    before = len(relay.talks)
    # A dry run in a workflow: the step shows what would go, and nothing goes.
    view, step = mailed(base, "p158-dry", "P158_RELAY", dry_run=True)
    out = step["output"]
    assert view["state"] == "succeeded" and (out["status"], out["delivery_mode"]) == ("dry_run", "dry_run"), out
    assert out["payload"] == {"channel": "email", "from": SENDER, "to": ["ops@example.com", "client@example.org"],
                              "subject": "Order 7 ✓ paid", "severity": "success",
                              "text": "Olá João,\n.a line that starts with a dot\nTotal: 12,50 €"}, out["payload"]
    # The editor's test, as a preview. It needs no server named at all.
    body = {"channel": "email", "title": "Hello {{input.name}}", "message": "Hi.", "email_from": SENDER,
            "email_to": "{{input.email}}", "dry_run": True, "input": {"name": "Ana", "email": "ana@example.org"}}
    preview = call(base, "/api/nodes/notify/test", method="POST", payload=body)
    assert preview["ok"] and preview["status"] == "dry_run" and preview["payload"]["to"] == ["ana@example.org"], preview
    assert preview["payload"]["subject"] == "Hello Ana", preview
    assert len(relay.talks) == before, "a preview reached the mail server"
    # Without the sender or an address there is nothing to show.
    missing = call(base, "/api/nodes/notify/test", method="POST", payload={**body, "email_to": None})
    assert missing["ok"] is False and "email_from and email_to" in missing["error"], missing
    # The same test, live: one message.
    live = call(base, "/api/nodes/notify/test", method="POST", payload={**body, "dry_run": False, "smtp_url_env": "P158_RELAY"})
    assert live["ok"] and live["status"] == "delivered" and live["response_status"] == 250, live
    assert len(relay.talks) == before + 1 and relay.talks[-1]["to"] == ["ana@example.org"]
    assert read(relay.talks[-1])["Subject"] == "Hello Ana"
    # Live with no server named.
    unnamed = call(base, "/api/nodes/notify/test", method="POST", payload={**body, "dry_run": False})
    assert unnamed["ok"] is False and "requires smtp_url_env" in unnamed["error"], unnamed
    # The health check of a workflow names the variable that is missing.
    report = call(base, "/api/workflows/preflight", method="POST", payload={"workspace_id": "default", "graph": mailer("p158-check", "P158_UNSET")})
    assert any(item.get("code") == "notify_env_missing" and "P158_UNSET" in item.get("message", "")
               for item in report["checks"]), report["checks"]
    return 1


def refused_when_saved(base):
    for change, word in [
        ({"email_from": "Shop <shop@example.com>"}, "email_from is not a plain address"),
        ({"email_from": "shop@example.com\r\nBcc: x@example.com"}, "email_from is not a plain address"),
        ({"smtp_url_env": "smtp_url"}, "smtp_url_env must be an uppercase environment variable name"),
        ({"email_to": "x" * 513}, "email_to is empty, too large"),
        ({"email_html": "<b>paid</b>"}, "email_html"),
    ]:
        workflow = mailer("p158-bad", "P158_RELAY")
        workflow["nodes"][1]["notify"].update(change)
        refusal = call(base, "/api/workflows", method="POST", status=(400, 422),
                       payload={"workflow": workflow, "expected_revision": None})
        said = refusal if isinstance(refusal, dict) else {"message": refusal[0].decode(errors="replace")}
        assert word in json.dumps(said), (change, said)
    return 5


def nowhere(base, folder, views, urls):
    """Neither a URL nor the account is in an answer or on disk; only the variable's name is."""
    notifications = call(base, "/api/notifications?limit=80")
    audit = call(base, "/api/audit")
    exported = call(base, "/api/workflows/p158-tls")
    spoken = json.dumps([views, notifications, audit, exported])
    stored = b"".join(path.read_bytes() for path in Path(folder).glob("p158.db*"))
    for secret in (PASSWORD, quote(PASSWORD, safe=""), USER, quote(USER, safe=""), "@127.0.0.1", *urls):
        assert secret not in spoken, f"{secret!r} is in an answer"
        assert secret.encode() not in stored, f"{secret!r} is in the database file"
    assert "P158_TLS" in spoken and b"P158_TLS" in stored


def an_older_database(folder):
    """A notifications table that does not take `email` is made again, with its rows."""
    path = Path(folder) / "older.db"
    with launch(test_binary(), path) as base:
        kept = call(base, "/api/nodes/notify/test", method="POST",
                    payload={"channel": "in_app", "title": "Before", "message": "kept"})
        assert kept["ok"], kept
    connection = sqlite3.connect(path)
    made, = connection.execute("SELECT sql FROM sqlite_master WHERE name='notifications'").fetchone()
    version, = connection.execute("PRAGMA user_version").fetchone()
    assert ",'email')" in made, made
    # Back to the table as it was made before: the same, without the channel.
    connection.executescript(f"""
        ALTER TABLE notifications RENAME TO newer;
        {made.replace(",'email')", ")")};
        INSERT INTO notifications SELECT * FROM newer;
        DROP TABLE newer;
        CREATE INDEX notifications_workspace ON notifications(workspace_id, created_at DESC, id);
        CREATE INDEX notifications_unread ON notifications(workspace_id, read_at, created_at DESC);
    """)
    try:
        connection.execute("INSERT INTO notifications SELECT 'x',workspace_id,run_id,node_id,'email',title,message,severity,"
                           "delivery_mode,status,payload_json,response_status,error_message,read_at,created_at FROM notifications")
        raise AssertionError("the older table took an email")
    except sqlite3.IntegrityError:
        pass
    connection.commit()
    connection.close()
    for _ in range(2):
        with launch(test_binary(), path) as base:
            listed = call(base, "/api/notifications")["notifications"]
            assert [item["title"] for item in listed if item["channel"] == "in_app"] == ["Before"], listed
            shown = call(base, "/api/nodes/notify/test", method="POST", payload={
                "channel": "email", "title": "After", "message": "m", "email_from": SENDER, "email_to": "ops@example.com"})
            assert shown["ok"] and shown["status"] == "dry_run", shown
    connection = sqlite3.connect(path)
    after, = connection.execute("SELECT sql FROM sqlite_master WHERE name='notifications'").fetchone()
    rows = connection.execute("SELECT channel, title FROM notifications ORDER BY created_at, id").fetchall()
    indexes = {name for name, in connection.execute("SELECT name FROM sqlite_master WHERE type='index' AND tbl_name='notifications'")}
    leftovers = connection.execute("SELECT COUNT(*) FROM sqlite_master WHERE name LIKE '%before_email%'").fetchone()[0]
    assert ",'email')" in after and connection.execute("PRAGMA user_version").fetchone()[0] == version, after
    assert rows == [("in_app", "Before"), ("email", "After"), ("email", "After")], rows
    assert {"notifications_workspace", "notifications_unread"} <= indexes and leftovers == 0, (indexes, leftovers)
    assert connection.execute("PRAGMA integrity_check").fetchone()[0] == "ok"
    connection.close()
    return len(rows)


def main():
    with TemporaryDirectory() as folder:
        ours, trusted = certificate(folder, "ours")
        theirs, _ = certificate(folder, "theirs")
        accounts = {USER: PASSWORD}
        box = Box(context=ours, implicit=True, accounts=accounts)
        starttls = Box(context=ours, starttls=True, accounts=accounts)
        no_tls = Box(accounts=accounts)
        stranger_tls = Box(context=theirs, implicit=True, accounts=accounts)
        stranger_starttls = Box(context=theirs, starttls=True, accounts=accounts)
        relay = Box()
        relay_with_accounts = Box(accounts=accounts)
        picky = Box(refused={"gone@example.com"})
        with socket.socket() as probe:
            probe.bind(("127.0.0.1", 0))
            dead = probe.getsockname()[1]
        os.environ.update({
            "SSL_CERT_FILE": str(trusted),
            "P158_TLS": box.url("smtps"),
            "P158_STARTTLS": starttls.url("smtp"),
            "P158_NO_TLS": no_tls.url("smtp"),
            "P158_STRANGER_TLS": stranger_tls.url("smtps"),
            "P158_STRANGER_STARTTLS": stranger_starttls.url("smtp"),
            "P158_RELAY": relay.url("smtp", account=False, options="?tls=none"),
            "P158_RELAY_AUTH": relay_with_accounts.url("smtp", options="?tls=none"),
            "P158_RELAY_NO_AUTH": relay.url("smtp", options="?tls=none"),
            "P158_WRONG": box.url("smtps").replace(quote(PASSWORD, safe=""), "wrong"),
            "P158_PICKY": picky.url("smtp", account=False, options="?tls=none"),
            "P158_DEAD": f"smtp://127.0.0.1:{dead}?tls=none",
            "P158_WEB": "https://mail.example.com",
            "P158_ODD": relay.url("smtp", account=False, options="?tls=none&verify=off"),
        })
        os.environ.pop("P158_UNSET", None)
        with launch(test_binary(), Path(folder) / "p158.db") as base:
            report = {"studio_phase158_notify_email": "passed"}
            report["delivered_over_tls"] = delivered_over_tls(base, box)
            report["over_starttls"] = over_starttls(base, starttls)
            report["nothing_in_the_clear"] = nothing_in_the_clear(base, no_tls, stranger_tls, stranger_starttls)
            report["a_plain_relay"] = a_plain_relay(base, relay, relay_with_accounts)
            report["refused"] = refused(base, box, relay, picky)
            report["shown_not_sent"] = shown_not_sent(base, relay)
            report["refused_when_saved"] = refused_when_saved(base)
            views = [call(base, f"/api/runs/{run_id}") for run_id in range(1, 6)]
            nowhere(base, folder, views, [value for name, value in os.environ.items()
                                          if name.startswith("P158_") and name != "P158_WEB"])
            report["messages_received"] = sum(1 for server in (box, starttls, relay, relay_with_accounts)
                                              for talk in server.talks if talk["data"] is not None)
        report["rows_of_an_older_database"] = an_older_database(folder)
        print(json.dumps(report))
    return 0


if __name__ == "__main__":
    sys.exit(main())
