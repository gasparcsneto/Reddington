"""Exercise the two-way channel gateways (Telegram, Slack, Discord relay,
WhatsApp/Evolution) against local stand-ins for each channel API, and the
multi-worker queue with its metrics in /api/system/health."""

import hashlib
import hmac
import json
import os
import sqlite3
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary

ENV = {
    "PHASE40_TG_TOKEN": "phase40-telegram-token-value",
    "PHASE40_TG_SECRET": "phase40-telegram-hook-value",
    "PHASE40_SLACK_TOKEN": "phase40-slack-token-value",
    "PHASE40_SLACK_SIGNING": "phase40-slack-signing-value",
    "PHASE40_DISCORD_TOKEN": "phase40-discord-token-value",
    "PHASE40_DISCORD_SECRET": "phase40-discord-relay-value",
    "PHASE40_WA_KEY": "phase40-evolution-key-value",
    "PHASE40_WA_SECRET": "phase40-evolution-hook-value",
}
SECRETS = list(ENV.values())
SENT = {"telegram": [], "slack": [], "discord": [], "whatsapp": []}
SLOW = {"active": 0, "peak": 0, "served": 0}
LOCK = threading.Lock()


class Handler(BaseHTTPRequestHandler):
    """Stand-ins for the Telegram, Slack, Discord and Evolution send APIs."""

    def log_message(self, format, *args):
        return

    def reply(self, payload, status=200):
        body = json.dumps(payload).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        if self.path.startswith("/slow"):
            with LOCK:
                SLOW["active"] += 1
                SLOW["peak"] = max(SLOW["peak"], SLOW["active"])
            time.sleep(0.7)
            with LOCK:
                SLOW["active"] -= 1
                SLOW["served"] += 1
            return self.reply({"slow": True})
        self.reply({"error": "not found"}, 404)

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers.get("Content-Length", "0"))) or b"{}")
        if self.path == f"/bot{ENV['PHASE40_TG_TOKEN']}/sendMessage":
            SENT["telegram"].append(body)
            return self.reply({"ok": True, "result": {"message_id": 1}})
        if self.path == "/slack/chat.postMessage":
            if self.headers.get("Authorization") != f"Bearer {ENV['PHASE40_SLACK_TOKEN']}":
                return self.reply({"ok": False, "error": "invalid_auth"})
            if body.get("channel") == "CGONE":
                return self.reply({"ok": False, "error": "channel_not_found"})
            SENT["slack"].append(body)
            return self.reply({"ok": True})
        if self.path.startswith("/discord/channels/") and self.path.endswith("/messages"):
            if self.headers.get("Authorization") != f"Bot {ENV['PHASE40_DISCORD_TOKEN']}":
                return self.reply({"message": "401: Unauthorized"}, 401)
            SENT["discord"].append({"channel": self.path.split("/")[3], **body})
            return self.reply({"id": "1"})
        if self.path == "/evo/message/sendText/main":
            if self.headers.get("apikey") != ENV["PHASE40_WA_KEY"]:
                return self.reply({"error": "unauthorized"}, 401)
            SENT["whatsapp"].append(body)
            return self.reply({"key": {"id": "out-1"}}, 201)
        self.reply({"error": "not found"}, 404)


def call(base, path, *, method="GET", payload=None, status=200, headers=None, raw_body=None):
    body = raw_body if raw_body is not None else (None if payload is None else json.dumps(payload).encode())
    sent = {"Content-Type": "application/json"} if body is not None else {}
    sent.update(headers or {})
    try:
        response = urlopen(Request(base + path, body, sent, method=method), timeout=30)
    except HTTPError as error:
        response = error
    with response:
        data = response.read()
        assert response.status == status, (path, response.status, status, data)
        return json.loads(data) if data else None


def wait_for(check, what, timeout=30):
    deadline = time.time() + timeout
    while time.time() < deadline:
        value = check()
        if value:
            return value
        time.sleep(0.1)
    raise AssertionError(f"timed out waiting for {what}")


def slack_headers(body, secret, timestamp=None):
    timestamp = str(int(time.time()) if timestamp is None else timestamp)
    signature = hmac.new(secret.encode(), f"v0:{timestamp}:".encode() + body, hashlib.sha256).hexdigest()
    return {"X-Slack-Request-Timestamp": timestamp, "X-Slack-Signature": f"v0={signature}"}


def main():
    binary = test_binary()
    mock = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    mock_base = f"http://127.0.0.1:{mock.server_address[1]}"
    replies = []
    try:
        with TemporaryDirectory() as tmp:
            os.environ.update({**ENV, "REDDINGTON_ALLOW_LOCAL_CHANNELS": "1", "REDDINGTON_WORKERS": "4"})
            database = Path(tmp) / "phase40.sqlite"
            with launch(binary, database) as base:
                def api(path, **kwargs):
                    reply = call(base, path, **kwargs)
                    replies.append(reply)
                    return reply

                # ---- Multi-worker queue -------------------------------------------------
                health = api("/api/system/health")["queue"]
                assert health["workers_configured"] == 4, health
                wait_for(lambda: call(base, "/api/system/health")["queue"]["workers_alive"] == 4, "four live workers")
                call(base, "/api/workflows", method="POST", status=201, payload={"expected_revision": None, "workflow": {
                    "schema_version": 26, "id": "slow-fetch", "name": "Slow fetch", "permission_mode": "full_access",
                    "nodes": [{"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
                              {"id": "fetch", "kind": "http", "http": {
                                  "method": "GET", "url": f"{mock_base}/slow", "timeout_ms": 20000,
                                  "allow_private_hosts": True}}],
                    "edges": [{"from": "start", "from_port": "main", "to": "fetch", "to_port": "main"}]}})
                started = time.time()
                runs = [call(base, "/api/runs", method="POST", status=202,
                             payload={"workflow_id": "slow-fetch", "input": {"n": n}})["run_id"] for n in range(8)]
                busy = wait_for(lambda: call(base, "/api/system/health")["queue"]["workers_busy"] >= 2, "busy workers")
                assert busy
                wait_for(lambda: all(call(base, f"/api/runs/{run}")["state"] == "succeeded" for run in runs),
                         "the slow runs", timeout=60)
                elapsed = time.time() - started
                assert SLOW["served"] == 8, SLOW
                assert SLOW["peak"] >= 3, f"steps did not overlap across workers: {SLOW}"
                assert elapsed < 8 * 0.7, f"8 slow steps took {elapsed:.1f}s, no faster than one worker"
                queue = api("/api/system/health")["queue"]
                assert queue["peak_concurrency"] >= 3 and queue["claims"] >= 16, queue
                assert queue["workers_alive"] == 4 and len(queue["workers"]) == 4, queue
                assert {worker["claimed"] > 0 for worker in queue["workers"]} == {True}, queue["workers"]
                assert queue["open_runs"] == 0 and queue["leased_steps"] == 0, queue

                # ---- Gateways -----------------------------------------------------------
                call(base, "/api/workflows", method="POST", status=201, payload={"expected_revision": None, "workflow": {
                    "schema_version": 26, "id": "echo-bot", "name": "Echo bot", "permission_mode": "full_access",
                    "nodes": [{"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
                              {"id": "answer", "kind": "transform", "transform": {
                                  "operation": "template", "output_field": "reply",
                                  "template": "You said: {{input.text}} (via {{input.channel}})"}}],
                    "edges": [{"from": "start", "from_port": "main", "to": "answer", "to_port": "main"}]}})

                def gateway(gateway_id, channel, token_env, secret_env, **extra):
                    return api("/api/channels", method="POST", status=201, payload={
                        "id": gateway_id, "name": f"{channel} bot", "channel": channel, "workflow_id": "echo-bot",
                        "token_env": token_env, "secret_env": secret_env, **extra})

                telegram = gateway("tg", "telegram", "PHASE40_TG_TOKEN", "PHASE40_TG_SECRET", base_url=mock_base)
                assert telegram["token_present"] and telegram["secret_present"], telegram
                assert telegram["inbound_path"] == "/api/channels/tg/inbound", telegram
                gateway("sl", "slack", "PHASE40_SLACK_TOKEN", "PHASE40_SLACK_SIGNING", base_url=f"{mock_base}/slack")
                gateway("dc", "discord", "PHASE40_DISCORD_TOKEN", "PHASE40_DISCORD_SECRET", base_url=f"{mock_base}/discord")
                gateway("wa", "whatsapp", "PHASE40_WA_KEY", "PHASE40_WA_SECRET", base_url=f"{mock_base}/evo", instance="main")

                # Secret values are refused; only environment variable names are stored.
                for bad in ({"token_env": ENV["PHASE40_TG_TOKEN"]}, {"token": "x"}, {"api_key": "x"}):
                    call(base, "/api/channels", method="POST", status=400, payload={
                        "id": "bad", "name": "Bad", "channel": "telegram", "workflow_id": "echo-bot",
                        "token_env": "PHASE40_TG_TOKEN", "secret_env": "PHASE40_TG_SECRET", **bad})
                call(base, "/api/channels", method="POST", status=409, payload={
                    "id": "tg", "name": "Dup", "channel": "telegram", "workflow_id": "echo-bot",
                    "token_env": "PHASE40_TG_TOKEN", "secret_env": "PHASE40_TG_SECRET"})

                def settled(gateway_id, count):
                    def check():
                        messages = call(base, f"/api/channels/{gateway_id}/messages")["messages"]
                        inbound = [m for m in messages if m["direction"] == "in"]
                        return messages if len(inbound) >= count and all(m["status"] != "received" for m in inbound) else None
                    return wait_for(check, f"{gateway_id} replies")

                # Telegram: secret header, reply to the same chat, retries deduplicated.
                update = {"update_id": 9001, "message": {"message_id": 5, "chat": {"id": 4242},
                                                         "from": {"id": 7, "username": "ana"}, "text": "hello"}}
                call(base, "/api/channels/tg/inbound", method="POST", status=401, payload=update)
                call(base, "/api/channels/tg/inbound", method="POST", status=401, payload=update,
                     headers={"X-Telegram-Bot-Api-Secret-Token": "wrong"})
                tg_headers = {"X-Telegram-Bot-Api-Secret-Token": ENV["PHASE40_TG_SECRET"]}
                accepted = api("/api/channels/tg/inbound", method="POST", payload=update, headers=tg_headers)
                assert accepted["ok"] and accepted["run_id"] and not accepted["duplicate"], accepted
                again = api("/api/channels/tg/inbound", method="POST", payload=update, headers=tg_headers)
                assert again["duplicate"] and again["run_id"] == accepted["run_id"], again
                run = api(f"/api/runs/{accepted['run_id']}")
                assert run["input"]["chat_id"] == "4242" and run["input"]["user"] == "ana", run["input"]
                log = settled("tg", 1)
                assert SENT["telegram"] == [{"chat_id": "4242", "text": "You said: hello (via telegram)"}], SENT["telegram"]
                assert [m["status"] for m in log if m["direction"] == "in"] == ["replied"], log
                ignored = api("/api/channels/tg/inbound", method="POST", headers=tg_headers,
                              payload={"update_id": 9002, "edited_message": {"text": "x"}})
                assert ignored == {"ok": True, "ignored": "not a message update"}, ignored
                call(base, "/api/channels/unknown/inbound", method="POST", status=401, payload=update, headers=tg_headers)

                # Slack: signed requests, the URL verification handshake, threaded replies.
                challenge = json.dumps({"type": "url_verification", "challenge": "c-123"}).encode()
                signing = ENV["PHASE40_SLACK_SIGNING"]
                shake = api("/api/channels/sl/inbound", method="POST", raw_body=challenge,
                            headers=slack_headers(challenge, signing))
                assert shake == {"challenge": "c-123"}, shake
                event = json.dumps({"type": "event_callback", "event_id": "Ev40", "event": {
                    "type": "app_mention", "channel": "C40", "user": "U40", "text": "status?", "ts": "1700.5"}}).encode()
                call(base, "/api/channels/sl/inbound", method="POST", status=401, raw_body=event,
                     headers=slack_headers(event, "another-signing-secret"))
                call(base, "/api/channels/sl/inbound", method="POST", status=401, raw_body=event,
                     headers=slack_headers(event, signing, timestamp=int(time.time()) - 3600))
                call(base, "/api/channels/sl/inbound", method="POST", status=401, raw_body=event + b" ",
                     headers=slack_headers(event, signing))
                api("/api/channels/sl/inbound", method="POST", raw_body=event, headers=slack_headers(event, signing))
                settled("sl", 1)
                assert SENT["slack"] == [{"channel": "C40", "text": "You said: status? (via slack)",
                                          "thread_ts": "1700.5"}], SENT["slack"]
                # Slack reports API errors with HTTP 200; they are recorded as failures.
                gone = json.dumps({"type": "event_callback", "event_id": "Ev41", "event": {
                    "type": "message", "channel": "CGONE", "user": "U40", "text": "anyone?", "ts": "1701.0"}}).encode()
                api("/api/channels/sl/inbound", method="POST", raw_body=gone, headers=slack_headers(gone, signing))
                failed = [m for m in settled("sl", 2) if m["direction"] == "in" and m["peer"] == "CGONE"]
                assert failed[0]["status"] == "failed" and "channel_not_found" in failed[0]["detail"], failed

                # Discord relay and WhatsApp (Evolution API): shared-secret header.
                relay = {"X-Reddington-Channel-Secret": ENV["PHASE40_DISCORD_SECRET"]}
                call(base, "/api/channels/dc/inbound", method="POST", status=401,
                     payload={"id": "1", "channel_id": "777", "content": "yo"},
                     headers={"X-Reddington-Channel-Secret": ENV["PHASE40_WA_SECRET"]})
                api("/api/channels/dc/inbound", method="POST", headers=relay,
                    payload={"id": "1", "channel_id": "777", "author": {"username": "cy"}, "content": "yo"})
                settled("dc", 1)
                assert SENT["discord"] == [{"channel": "777", "content": "You said: yo (via discord)"}], SENT["discord"]
                upsert = {"event": "messages.upsert", "instance": "main", "data": {
                    "key": {"remoteJid": "5511999990000@s.whatsapp.net", "fromMe": False, "id": "WA1"},
                    "pushName": "Bia", "message": {"conversation": "oi"}}}
                api("/api/channels/wa/inbound", method="POST", payload=upsert,
                    headers={"Authorization": f"Bearer {ENV['PHASE40_WA_SECRET']}"})
                settled("wa", 1)
                assert SENT["whatsapp"] == [{"number": "5511999990000", "text": "You said: oi (via whatsapp)"}], SENT["whatsapp"]
                echo = {**upsert, "data": {**upsert["data"], "key": {**upsert["data"]["key"], "fromMe": True, "id": "WA2"}}}
                mine = api("/api/channels/wa/inbound", method="POST", payload=echo,
                           headers={"X-Reddington-Channel-Secret": ENV["PHASE40_WA_SECRET"]})
                assert mine["ignored"] == "sent by this account", mine

                # Operator-initiated send, and a disabled gateway refusing inbound traffic.
                sent = api("/api/channels/dc/send", method="POST", payload={"chat_id": "778", "text": "Deploy finished"})
                assert sent["sent"] and SENT["discord"][-1] == {"channel": "778", "content": "Deploy finished"}, sent
                call(base, "/api/channels/dc/send", method="POST", status=400, payload={"chat_id": "general", "text": "x"})
                assert api("/api/channels/tg", method="PATCH", payload={"enabled": False})["enabled"] is False
                call(base, "/api/channels/tg/inbound", method="POST", status=401, headers=tg_headers,
                     payload={**update, "update_id": 9003})
                api("/api/channels/tg", method="PATCH", payload={"enabled": True})

                # Routine deliveries: an inbox item published after the rule is forwarded once.
                rule = api("/api/channels/sl/routine-deliveries", method="POST", status=201,
                           payload={"chat_id": "CROUTINE", "profile": "alpha", "routine_key": "digest"})
                call(base, "/api/channels/sl/routine-deliveries", method="POST", status=400,
                     payload={"chat_id": "bad chat", "profile": "alpha"})
                assert len(api("/api/channels/sl/routine-deliveries")["deliveries"]) == 1
                # The routine scheduler needs member identities; seed its published inbox row directly.
                with sqlite3.connect(database, timeout=10) as connection:
                    routine = connection.execute(
                        "INSERT INTO profile_routines(profile,routine_key,title,anchor_ms,interval_ms,grace_ms,misfire,"
                        "revision,enabled,configured_ms) VALUES ('alpha','digest','Daily digest',1000,60000,0,'skip',1,0,1000)"
                    ).lastrowid
                    connection.execute(
                        "INSERT INTO profile_routine_inbox(profile,routine,scheduled_ms,published_ms) VALUES ('alpha',?,2000,3000)",
                        (routine,))
                wait_for(lambda: any(m.get("channel") == "CROUTINE" for m in SENT["slack"]), "the routine forward")
                time.sleep(1.2)
                forwards = [m for m in SENT["slack"] if m.get("channel") == "CROUTINE"]
                assert forwards == [{"channel": "CROUTINE", "text": "⏰ Daily digest (digest)"}], forwards
                call(base, f"/api/channels/sl/routine-deliveries/{rule['id']}", method="DELETE", status=204)

                # An agent profile can be the target: a reply workflow is published for it.
                profile = api("/api/agent-profiles")
                profile = (profile if isinstance(profile, list) else profile.get("profiles", []))[0]["id"]
                agent = api("/api/channels", method="POST", status=201, payload={
                    "id": "helpdesk", "name": "Helpdesk", "channel": "slack", "agent_profile_id": profile,
                    "token_env": "PHASE40_SLACK_TOKEN", "secret_env": "PHASE40_SLACK_SIGNING"})
                assert agent["workflow_id"] == "channel-helpdesk", agent
                stored = api("/api/workflows/channel-helpdesk")
                assert profile in json.dumps(stored) and "{{input.text}}" in json.dumps(stored), stored
                call(base, "/api/channels/helpdesk", method="DELETE", status=204)
                call(base, "/api/channels/helpdesk", status=404)

                listing = api("/api/channels")
                assert {g["id"] for g in listing["gateways"]} == {"tg", "sl", "dc", "wa"}, listing
                assert listing["local_hosts_allowed"] is True, listing

                # Secret hygiene: no token or verification secret in any API reply.
                leaked = [secret for secret in SECRETS if secret in json.dumps(replies)]
                assert not leaked, leaked
            blob = b"".join(path.read_bytes() for path in Path(tmp).glob("phase40.sqlite*"))
            for secret in SECRETS:
                assert secret.encode() not in blob, f"{secret[:14]}… was written to SQLite"
            with sqlite3.connect(database) as connection:
                version = connection.execute("PRAGMA user_version").fetchone()[0]
                assert version == 58, version
                row = connection.execute("SELECT token_env, secret_env FROM channel_gateways WHERE id='tg'").fetchone()
                assert row == ("PHASE40_TG_TOKEN", "PHASE40_TG_SECRET"), row
                stopped = connection.execute("SELECT COUNT(*) FROM queue_workers WHERE stopped=1").fetchone()[0]
                assert stopped == 4, f"workers did not sign off at shutdown: {stopped}"
    finally:
        mock.shutdown()
    print(json.dumps({"studio_phase40_channels_workers": "passed"}))


if __name__ == "__main__":
    sys.exit(main())
