"""An email that may have been delivered is not sent a second time.

Through the real server and mail relays of this test. Checked here:

* a relay that takes the whole message and loses its answer, on a node that
  asks for three retries: one message reaches the relay, the step stops with
  "may have been delivered", and the receipt and the notification name the
  Message-ID the relay saw;
* a relay that answers "no" after the message (554), on a node that asks for
  retries: every retry sends, each time with the same Message-ID;
* a relay that says "later" twice and then takes it: the run succeeds;
* a run cancelled while the relay holds its answer: nothing is sent again,
  and the receipt ends as of unknown outcome;
* a server killed while the relay holds its answer, and started again: the
  step is run again and does not send;
* a workflow whose workspace cannot be read when its notify step runs: no
  message leaves and no notification is filed anywhere, for an email and for
  an in-app notification.

The relays speak just enough SMTP for that. No real mail server was used.
"""
import email
import email.policy
import json
import os
import signal
import socketserver
import sqlite3
import sys
import threading
import time
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase25_api_smoke import call
from studio_phase154_http_form_body_smoke import save
from studio_phase158_notify_email_smoke import SENDER

ENDED = {"succeeded", "dead_letter", "cancelled", "failed"}


class Talk(socketserver.StreamRequestHandler):
    def say(self, line):
        self.wfile.write(line.encode() + b"\r\n")
        self.wfile.flush()

    def handle(self):
        relay = self.server
        try:
            self.say("220 test relay")
            while line := self.rfile.readline():
                verb = line.decode("utf-8", "replace").split(" ", 1)[0].strip().upper()
                if verb == "EHLO":
                    self.say("250 test")
                elif verb in ("MAIL", "RCPT", "RSET", "NOOP"):
                    self.say("250 ok")
                elif verb == "DATA":
                    self.say("354 go on")
                    lines = []
                    while (part := self.rfile.readline()) not in (b".\r\n", b""):
                        lines.append(part[1:] if part.startswith(b".") else part)
                    # The whole message is here: a real relay could deliver it now.
                    relay.messages.append(email.message_from_bytes(b"".join(lines), policy=email.policy.default))
                    verdict = relay.verdicts.pop(0) if len(relay.verdicts) > 1 else relay.verdicts[0]
                    if verdict == "lost":
                        return
                    if verdict == "held":
                        relay.release.wait(60)
                        return
                    self.say(f"{verdict} verdict")
                elif verb == "QUIT":
                    self.say("221 bye")
                    return
                else:
                    self.say("502 not here")
        except OSError:
            return


class Relay(socketserver.ThreadingTCPServer):
    """Takes every message. What it says afterwards is the next of `verdicts` (the last one for good)."""
    allow_reuse_address = True
    daemon_threads = True

    def __init__(self, *verdicts):
        self.verdicts, self.messages, self.release = list(verdicts), [], threading.Event()
        super().__init__(("127.0.0.1", 0), Talk)
        threading.Thread(target=self.serve_forever, daemon=True).start()

    @property
    def url(self):
        return f"smtp://127.0.0.1:{self.server_address[1]}?tls=none"

    def ids(self):
        return [message["Message-ID"] for message in self.messages]


def flow(workflow_id, notify, *, retries=3, wait_ms=None):
    nodes = [{"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}}]
    if wait_ms is not None:
        nodes.append({"id": "pause", "kind": "wait", "wait_ms": wait_ms})
    nodes.append({"id": "mail", "kind": "notify", "retry": {"max_retries": retries, "backoff_ms": 10}, "notify": notify})
    edges = [{"from": a["id"], "from_port": "main", "to": b["id"], "to_port": "main"} for a, b in zip(nodes, nodes[1:])]
    return {"schema_version": 26, "id": workflow_id, "name": workflow_id, "permission_mode": "full_access",
            "nodes": nodes, "edges": edges}


def mailer(workflow_id, env, **more):
    return flow(workflow_id, {"channel": "email", "title": "Order {{input.order}}", "message": "Paid.",
                              "severity": "info", "smtp_url_env": env, "email_from": SENDER,
                              "email_to": "ops@example.com", "dry_run": False}, **more)


def start(base, workflow_id):
    return call(base, "/api/runs", method="POST", status=202,
                payload={"workflow_id": workflow_id, "input": {"order": 7}})["run_id"]


def ended(base, run_id, timeout=60):
    deadline = time.time() + timeout
    while time.time() < deadline:
        view = call(base, f"/api/runs/{run_id}")
        if view["state"] in ENDED:
            return view, next(item for item in view["steps"] if item["node_id"] == "mail")
        time.sleep(0.05)
    raise AssertionError(("run did not end", run_id, view))


def until(what, said, timeout=30):
    deadline = time.time() + timeout
    while time.time() < deadline:
        if (value := what()):
            return value
        time.sleep(0.05)
    raise AssertionError(said)


def receipt(db, run_id):
    with sqlite3.connect(f"file:{db}?mode=ro", uri=True, timeout=20) as connection:
        return connection.execute(
            "SELECT state,message_id FROM notify_email_receipts WHERE run_id=? AND node_id='mail'", (run_id,)).fetchone()


def notifications(db, run_id):
    with sqlite3.connect(f"file:{db}?mode=ro", uri=True, timeout=20) as connection:
        return connection.execute(
            "SELECT workspace_id,status,COALESCE(error_message,'') FROM notifications WHERE run_id=? ORDER BY created_at",
            (run_id,)).fetchall()


def unconfirmed(base):
    return call(base, "/api/system/health")["protection"]["email_deliveries"]["unconfirmed"]


def a_lost_answer(base, db, relay):
    save(base, mailer("p158u-lost", "P158U_LOST"))
    before = unconfirmed(base)
    run_id = start(base, "p158u-lost")
    view, step = ended(base, run_id)
    assert view["state"] == "dead_letter" and step["state"] != "succeeded", view
    # Three retries were asked for, and the message left once.
    time.sleep(1.5)
    [message_id] = relay.ids()
    assert message_id.startswith(f"<reddington.{run_id}.mail.") and message_id.endswith("@example.com>"), message_id
    # The step says why it stopped, with what to look for at the mail server.
    assert "may have been delivered" in step["failure"] and message_id in step["failure"], step
    assert receipt(db, run_id) == ("unknown", message_id), receipt(db, run_id)
    [(workspace, status, error)] = notifications(db, run_id)
    assert (workspace, status) == ("default", "failed") and "may have been delivered" in error and message_id in error, error
    assert unconfirmed(base) == before + 1, call(base, "/api/system/health")["protection"]
    return 5


def a_refusal_is_tried_again(base, db, relay):
    save(base, mailer("p158u-refused", "P158U_REFUSED", retries=2))
    run_id = start(base, "p158u-refused")
    view, step = ended(base, run_id)
    assert view["state"] == "dead_letter", view
    # A verdict of "no" delivered nothing: each retry the node asks for sends, as the same message.
    ids = relay.ids()
    assert len(ids) == 3 and len(set(ids)) == 1, ids
    assert receipt(db, run_id) == ("refused", ids[0]), receipt(db, run_id)
    errors = [error for _, _, error in notifications(db, run_id)]
    assert len(errors) == 3 and all("refused the message" in error and "may have been" not in error for error in errors), errors
    return 3


def later_then_taken(base, db, relay):
    save(base, mailer("p158u-later", "P158U_LATER"))
    run_id = start(base, "p158u-later")
    view, step = ended(base, run_id)
    assert view["state"] == "succeeded" and step["output"]["response_status"] == 250, view
    ids = relay.ids()
    assert len(ids) == 3 and len(set(ids)) == 1, ids
    assert receipt(db, run_id) == ("sent", ids[0]), receipt(db, run_id)
    return 2


def cancelled_while_held(base, db, relay):
    save(base, mailer("p158u-cancel", "P158U_CANCEL"))
    run_id = start(base, "p158u-cancel")
    until(lambda: relay.messages, "the message never reached the relay")
    assert receipt(db, run_id)[0] == "started", receipt(db, run_id)
    call(base, f"/api/runs/{run_id}/cancel", method="POST")
    view, _ = ended(base, run_id)
    assert view["state"] == "cancelled", view
    # Nobody runs the step any more: what became of the message is not known, and the receipt says so.
    until(lambda: receipt(db, run_id)[0] == "unknown", ("the receipt of a cancelled run", receipt(db, run_id)))
    relay.release.set()
    time.sleep(1.5)
    assert len(relay.messages) == 1 and receipt(db, run_id)[0] == "unknown", (relay.ids(), receipt(db, run_id))
    return 3


def unread_workspace(base, db, relay):
    """The workflow's row cannot be read when the notify step runs: nothing leaves, nothing is filed."""
    in_app = {"channel": "in_app", "title": "Order {{input.order}}", "message": "Paid.", "severity": "info"}
    save(base, mailer("p158u-unread-mail", "P158U_UNREAD", wait_ms=1500))
    save(base, flow("p158u-unread-app", in_app, wait_ms=1500))
    runs = {name: start(base, name) for name in ("p158u-unread-mail", "p158u-unread-app")}
    time.sleep(0.4)
    with sqlite3.connect(db, timeout=20) as connection:
        connection.execute("PRAGMA foreign_keys=OFF")
        assert connection.execute("DELETE FROM workflows WHERE id LIKE 'p158u-unread-%'").rowcount == 2
    for name, run_id in runs.items():
        view, step = ended(base, run_id, timeout=90)
        assert view["state"] == "dead_letter" and step["state"] != "succeeded" and not step.get("output"), (name, view)
        assert notifications(db, run_id) == [], (name, notifications(db, run_id))
    assert relay.messages == [] and receipt(db, runs["p158u-unread-mail"]) is None, relay.ids()
    with sqlite3.connect(f"file:{db}?mode=ro", uri=True, timeout=20) as connection:
        assert connection.execute("SELECT COUNT(*) FROM notifications WHERE title='Order 7' AND run_id IN (?,?)",
                                  tuple(runs.values())).fetchone()[0] == 0
    return 5


def killed_while_held(folder, relay):
    db = Path(folder) / "p158u-restart.db"
    with launch(test_binary(), db, include_pid=True) as (base, pid):
        save(base, mailer("p158u-restart", "P158U_RESTART"))
        run_id = start(base, "p158u-restart")
        until(lambda: relay.messages, "the message never reached the relay")
        assert receipt(db, run_id)[0] == "started", receipt(db, run_id)
        # The server stops without a word, with the message at the relay and no answer yet.
        os.kill(pid, signal.SIGKILL)
    with launch(test_binary(), db) as base:
        view, step = ended(base, run_id, timeout=90)
        assert view["state"] == "dead_letter" and step["state"] != "succeeded", view
        [message_id] = relay.ids()
        assert "earlier attempt" in step["failure"] and "may have been delivered" in step["failure"], step
        assert message_id in step["failure"] and receipt(db, run_id) == ("unknown", message_id), (step, receipt(db, run_id))
        assert unconfirmed(base) == 1, call(base, "/api/system/health")["protection"]
        relay.release.set()
        time.sleep(1.5)
        assert len(relay.messages) == 1, relay.ids()
    return 4


def main():
    with TemporaryDirectory() as folder:
        lost, refused, later = Relay("lost"), Relay("554"), Relay("451", "451", "250")
        cancel, restart, unread = Relay("held"), Relay("held"), Relay("250")
        os.environ.update({
            "REDDINGTON_JANITOR_SECS": "1",
            "P158U_LOST": lost.url, "P158U_REFUSED": refused.url, "P158U_LATER": later.url,
            "P158U_CANCEL": cancel.url, "P158U_RESTART": restart.url, "P158U_UNREAD": unread.url,
        })
        report = {"studio_phase158_email_uncertain": "passed"}
        db = Path(folder) / "p158u.db"
        with launch(test_binary(), db) as base:
            report["a_lost_answer"] = a_lost_answer(base, db, lost)
            report["a_refusal_is_tried_again"] = a_refusal_is_tried_again(base, db, refused)
            report["later_then_taken"] = later_then_taken(base, db, later)
            report["cancelled_while_held"] = cancelled_while_held(base, db, cancel)
            report["unread_workspace"] = unread_workspace(base, db, unread)
        report["killed_while_held"] = killed_while_held(folder, restart)
        print(json.dumps(report))
    return 0


if __name__ == "__main__":
    sys.exit(main())
