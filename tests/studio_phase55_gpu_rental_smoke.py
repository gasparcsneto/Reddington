"""Rented compute against a fake provider API and a real `sshd`: a person
approves a price inside the owner's ceilings, the instance becomes a compute
session, and it is destroyed when the session ends, until the provider
confirms it. The provider's key never leaves the server's environment."""

import getpass
import json
import os
import sqlite3
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase54_ssh_compute_smoke import Model, call, free_port, keygen, play, start_sshd, tool, wait_until

API_KEY = "phase55-provider-key-that-must-not-be-stored-or-shown"
LOCK = threading.Lock()
# How the fake provider behaves; each scenario sets what it needs.
CLOUD = {"instances": {}, "calls": [], "next": 1, "ready_after": 1, "price": 0.6, "create_status": 200,
         "destroy_failures": 0, "address": "127.0.0.1", "ssh_port": 0, "redirect_to": None, "elsewhere": []}


class Elsewhere(BaseHTTPRequestHandler):
    """Another origin: records what a redirect carried to it."""

    def log_message(self, format, *args):
        return

    def do_POST(self):
        self.do_GET()

    def do_GET(self):
        with LOCK:
            CLOUD["elsewhere"].append({name.lower(): value for name, value in self.headers.items()})
        body = b'{"data": {"id": "i-elsewhere"}}'
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


class Provider(BaseHTTPRequestHandler):
    """A GPU cloud's API, reduced to create, status and destroy."""

    def log_message(self, format, *args):
        return

    def answer(self, status, payload):
        body = json.dumps(payload).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def handle_call(self, method):
        length = int(self.headers.get("Content-Length", "0") or 0)
        body = json.loads(self.rfile.read(length) or b"null") if length else None
        with LOCK:
            CLOUD["calls"].append({"method": method, "path": self.path, "key": self.headers.get("X-Api-Key"), "body": body})
            if self.headers.get("X-Api-Key") != API_KEY:
                return self.answer(401, {"error": "bad key"})
            if method == "POST" and self.path == "/v1/instances":
                if CLOUD["redirect_to"]:
                    self.send_response(302)
                    self.send_header("Location", CLOUD["redirect_to"])
                    self.send_header("Content-Length", "0")
                    self.end_headers()
                    return None
                if CLOUD["create_status"] != 200:
                    return self.answer(CLOUD["create_status"], {"error": "no credit"})
                instance = f"i-{CLOUD['next']}"
                CLOUD["next"] += 1
                CLOUD["instances"][instance] = {"polls": 0, "state": "provisioning", "name": body["name"]}
                return self.answer(200, {"data": {"id": instance}})
            instance = CLOUD["instances"].get(self.path.rsplit("/", 1)[-1])
            if instance is None or not self.path.startswith("/v1/instances/"):
                return self.answer(404, {"error": "not found"})
            if method == "DELETE":
                if CLOUD["destroy_failures"] > 0:
                    CLOUD["destroy_failures"] -= 1
                    return self.answer(500, {"error": "try later"})
                instance["state"] = "terminated"
                return self.answer(200, {"data": {"status": "terminated"}})
            if instance["state"] == "provisioning":
                instance["polls"] += 1
                if CLOUD["ready_after"] is not None and instance["polls"] > CLOUD["ready_after"]:
                    instance["state"] = "running"
            data = {"status": instance["state"], "price": CLOUD["price"]}
            if instance["state"] == "running":
                data["ssh"] = [{"host": CLOUD["address"], "port": CLOUD["ssh_port"]}]
            return self.answer(200, {"data": data})

    def do_GET(self):
        self.handle_call("GET")

    def do_POST(self):
        self.handle_call("POST")

    def do_DELETE(self):
        self.handle_call("DELETE")


def states():
    with LOCK:
        return {name: instance["state"] for name, instance in CLOUD["instances"].items()}


def rental(base, rental_id):
    return next(entry for entry in call(base, "/api/compute/providers")["rentals"] if entry["id"] == rental_id)


def approve(base, minutes, status=200, provider="gpu"):
    card = call(base, f"/api/compute/providers/{provider}/quote?minutes={minutes}")
    return card, call(base, "/api/compute/rentals", method="POST", status=status,
                      payload={"provider_id": provider, "minutes": minutes, "accept_usd": card["max_usd"]})


def wait_rental(base, rental_id, wanted, seconds=40):
    wait_until(lambda: rental(base, rental_id)["status"] in wanted, seconds,
               f"rental {rental_id} did not reach {wanted}: {rental(base, rental_id)}")
    return rental(base, rental_id)


def main():
    binary = test_binary()
    model = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    cloud = ThreadingHTTPServer(("127.0.0.1", 0), Provider)
    elsewhere = ThreadingHTTPServer(("127.0.0.1", 0), Elsewhere)
    for server in (model, cloud, elsewhere):
        threading.Thread(target=server.serve_forever, daemon=True).start()
    sshd = None
    try:
        with TemporaryDirectory() as tmp:
            tmp = Path(tmp)
            keys = tmp / "keys"
            keys.mkdir(mode=0o700)
            client_public = keygen(keys / "client_key")
            private_key = (keys / "client_key").read_text()
            CLOUD["ssh_port"] = free_port()
            sshd, host_key = start_sshd(keys, CLOUD["ssh_port"], client_public)
            workspace = tmp / "agent-workspace"
            workspace.mkdir()
            remote = tmp / "rented_work"
            database = tmp / "phase55.sqlite"
            os.environ.update({
                "REDDINGTON_AGENT_WORKSPACE": str(workspace), "P55_KEY_FILE": str(keys / "client_key"),
                "P55_PROVIDER_KEY": API_KEY, "REDDINGTON_JANITOR_SECS": "1"})
            api = f"http://127.0.0.1:{cloud.server_address[1]}"
            draft = {
                "id": "gpu", "name": "GPU cloud", "api_key_env": "P55_PROVIDER_KEY",
                "auth_header": "X-Api-Key", "auth_prefix": "",
                "manifest": {
                    "base_url": api,
                    "create": {"method": "POST", "path": "/v1/instances", "body": {"name": "{{name}}", "type": "gpu-small"}},
                    "status": {"method": "GET", "path": "/v1/instances/{{id}}"},
                    "destroy": {"method": "DELETE", "path": "/v1/instances/{{id}}"},
                    "id_path": "data.id", "state_path": "data.status", "ready_values": ["running"],
                    "gone_values": ["terminated"], "host_path": "data.ssh.0.host", "port_path": "data.ssh.0.port",
                    "hourly_usd_path": "data.price", "poll_seconds": 1, "start_minutes": 2},
                "hourly_usd": 0.6, "max_session_usd": 0.5, "max_month_usd": 5.0,
                "username": getpass.getuser(), "identity_file_env": "P55_KEY_FILE", "workdir": str(remote),
                "max_minutes": 120, "idle_minutes": 30, "allow_private_hosts": True}

            with launch(binary, database) as base:
                call(base, "/api/model-providers", method="POST", status=201, payload={
                    "id": "p54-model", "name": "p55", "kind": "openai_compatible", "classification": "standard",
                    "locality": "local", "model_id": "scripted", "base_url": f"http://127.0.0.1:{model.server_address[1]}/v1",
                    "enabled": True})

                # A provider is names and prices. A key where a NAME goes, or inside the manifest, is refused.
                manifest = draft["manifest"]
                for change in (
                    {"api_key_env": API_KEY},
                    {"auth_header": "X-Api-Key: " + API_KEY},
                    {"manifest": {**manifest, "create": {**manifest["create"], "body": {"api_key=": API_KEY}}}},
                    {"manifest": {**manifest, "destroy": {"method": "DELETE", "path": "/v1/instances"}}},
                    {"manifest": {**manifest, "status": {"method": "GET", "path": "/v1/../admin/{{id}}"}}},
                    {"allow_private_hosts": False},
                    {"hourly_usd": 0}, {"max_month_usd": 0.1}, {"identity_file_env": str(keys / "client_key")},
                ):
                    refused = call(base, "/api/compute/providers", method="POST", status=400, payload={**draft, **change})
                    assert API_KEY not in json.dumps(refused), refused
                call(base, "/api/compute/providers", method="POST", status=422, payload={**draft, "api_key": API_KEY})
                saved = call(base, "/api/compute/providers", method="POST", payload=draft)
                assert saved["api_key_status"] == "SET" and saved["month_usd"] == 0, saved

                # The provider stands as a compute host only its rentals fill in.
                hosts = {host["id"]: host for host in call(base, "/api/compute")["hosts"]}
                assert hosts["gpu"]["host"] == "unassigned.invalid" and "host_key" not in hosts["gpu"], hosts
                plain = {"id": "gpu", "name": "x", "host": "127.0.0.1", "username": "u", "identity_file_env": "P55_KEY_FILE", "workdir": "/srv/x"}
                call(base, "/api/compute/hosts", method="POST", payload=plain, status=409)
                call(base, "/api/compute/hosts/gpu", method="DELETE", status=409)
                refused = call(base, "/api/compute/sessions", method="POST", payload={"host_id": "gpu"}, status=409)
                assert "approve a rental" in json.dumps(refused), refused

                # The card says what the approval commits to; the ceilings hold.
                card = call(base, "/api/compute/providers/gpu/quote?minutes=10")
                assert card["hourly_usd"] == 0.6 and card["start_minutes"] == 2 and card["within_ceilings"], card
                assert abs(card["session_usd"] - 0.10) < 1e-9 and abs(card["max_usd"] - 0.12) < 1e-9, card
                over = call(base, "/api/compute/providers/gpu/quote?minutes=60")
                assert not over["within_ceilings"], over
                refused = call(base, "/api/compute/rentals", method="POST", status=400,
                               payload={"provider_id": "gpu", "minutes": 60, "accept_usd": over["max_usd"]})
                assert "ceiling of $0.50 per session" in json.dumps(refused), refused
                # A price other than the one that was read is not an approval.
                call(base, "/api/compute/rentals", method="POST", status=409,
                     payload={"provider_id": "gpu", "minutes": 10, "accept_usd": 0.01})
                call(base, "/api/compute/rentals", method="POST", status=422, payload={"provider_id": "gpu", "minutes": 10})
                assert CLOUD["calls"] == [], "the provider was called without an approval"

                # An agent can ask for the machine and sees its price; it cannot rent it.
                calls = play(base, "ask", [
                    tool("compute_hosts"),
                    tool("compute_run", host="gpu", command="echo should-not-run"),
                    tool("compute_request", host="gpu", reason="fine-tune the small model", minutes=10),
                ])
                listed = {host["id"]: host for host in calls[0]["result"]["hosts"]}
                assert listed["gpu"]["rented"] == {"hourly_usd": 0.6, "max_session_usd": 0.5}, listed
                assert not calls[1]["ok"] and calls[2]["result"]["status"] == "requested", calls
                assert CLOUD["calls"] == [], "an agent's request reached the provider"
                waiting = call(base, "/api/compute")["sessions"][0]

                # A person approves: the instance is created, its SSH answers, the waiting session opens.
                card, approved = approve(base, 10)
                assert approved["status"] == "creating" and approved["label"] == "reddington-gpu-1", approved
                call(base, "/api/compute/rentals", method="POST", status=409,
                     payload={"provider_id": "gpu", "minutes": 10, "accept_usd": card["max_usd"]})
                running = wait_rental(base, approved["id"], {"running"})
                assert running["instance_id"] == "i-1" and running["approved_by"] == "local-operator", running
                created = [entry for entry in CLOUD["calls"] if entry["method"] == "POST"]
                assert len(created) == 1 and created[0]["body"] == {"name": "reddington-gpu-1", "type": "gpu-small"}, created
                assert all(entry["key"] == API_KEY for entry in CLOUD["calls"])
                session = call(base, "/api/compute")["sessions"][0]
                assert session["id"] == waiting["id"] and session["status"] == "active" and session["minutes"] == 10, session
                assert session["info"]["processors"] >= 1 and session["granted_by"] == "local-operator", session
                host = {host["id"]: host for host in call(base, "/api/compute")["hosts"]}["gpu"]
                assert (host["host"], host["port"], host["host_key"]) == ("127.0.0.1", CLOUD["ssh_port"], host_key), host

                # The agent's compute tools work on the rented machine like on any host.
                calls = play(base, "use", [
                    tool("compute_run", host="gpu", command="echo rented-$((6*7)) > out.txt; cat out.txt"),
                    tool("compute_run", host="gpu", command="echo tick-55; sleep 31355", detach=True),
                ])
                assert calls[0]["ok"] and "rented-42" in calls[0]["result"]["stdout"], calls[0]
                assert calls[1]["ok"], calls[1]
                assert (remote / f"s-{session['id']}" / "out.txt").read_text().strip() == "rented-42"

                # Ending the session destroys the instance; the answer says the provider confirmed it.
                ended = call(base, f"/api/compute/sessions/{session['id']}/stop", method="POST", payload={})
                assert ended["jobs_stopped"] == 1 and ended["rental"]["destroyed"] is True, ended
                assert states()["i-1"] == "terminated"
                done = rental(base, approved["id"])
                assert done["status"] == "destroyed" and 0 < done["cost_usd"] < 0.05, done
                host = {host["id"]: host for host in call(base, "/api/compute")["hosts"]}["gpu"]
                assert host["host"] == "unassigned.invalid" and "host_key" not in host, host
                provider = call(base, "/api/compute/providers")["providers"][0]
                assert abs(provider["month_usd"] - done["cost_usd"]) < 1e-9, provider
                call(base, f"/api/compute/rentals/{approved['id']}/stop", method="POST", payload={}, status=409)

                # A provider that refuses the destroy is asked again until it confirms. Nothing
                # else is rented meanwhile, and the rental keeps counting.
                _, second = approve(base, 5)
                wait_rental(base, second["id"], {"running"})
                CLOUD["destroy_failures"] = 3
                stopped = call(base, f"/api/compute/rentals/{second['id']}/stop", method="POST", payload={})
                assert stopped["status"] == "destroying" and "HTTP 500" in stopped["last_error"], stopped
                assert states()["i-2"] == "running"
                approve(base, 5, status=409)
                call(base, "/api/compute/providers/gpu", method="DELETE", status=409)
                done = wait_rental(base, second["id"], {"destroyed"}, 30)
                assert done["attempts"] >= 3 and states()["i-2"] == "terminated", done
                assert call(base, "/api/compute")["sessions"][0]["status"] == "ended"

                # A provider that reports a higher price than the one approved gets its instance destroyed.
                CLOUD["price"] = 0.95
                _, pricey = approve(base, 5)
                failed = wait_rental(base, pricey["id"], {"destroyed"})
                assert "above the $0.6000/h that was approved" in failed["last_error"], failed
                assert states()["i-3"] == "terminated"
                assert all(entry["status"] != "active" for entry in call(base, "/api/compute")["sessions"])
                CLOUD["price"] = 0.6

                # An address this server will not connect to is refused, and the instance destroyed.
                CLOUD["address"] = "-oProxyCommand=touch${IFS}/tmp/p55-owned"
                _, hostile = approve(base, 5)
                failed = wait_rental(base, hostile["id"], {"destroyed"})
                assert "does not connect to" in failed["last_error"] and states()["i-4"] == "terminated", failed
                assert not Path("/tmp/p55-owned").exists()
                CLOUD["address"] = "127.0.0.1"

                # The provider refuses the create call: nothing exists, nothing is owed, nothing is counted.
                CLOUD["create_status"] = 402
                # Repeat close to janitor ticks: a fresh approval must never be
                # mistaken for a creation left behind by a stopped server.
                for _ in range(5):
                    _, broke = approve(base, 5)
                    failed = wait_rental(base, broke["id"], {"failed"})
                    assert "HTTP 402" in failed["last_error"] and failed["cost_usd"] == 0 and "instance_id" not in failed, failed
                    with LOCK:
                        sent = [entry for entry in CLOUD["calls"] if entry["method"] == "POST"
                                and entry["body"]["name"] == broke["label"]]
                    assert len(sent) == 1, sent
                    time.sleep(0.2)
                # The provider fails while creating: it may have created something this server holds no id
                # for and cannot destroy, so the person is told to look for it by name.
                CLOUD["create_status"] = 503
                _, unsure = approve(base, 5)
                lost = wait_rental(base, unsure["id"], {"unconfirmed"})
                assert "HTTP 503" in lost["last_error"] and "may have created an instance" in lost["last_error"], lost
                assert lost["label"] in lost["last_error"], lost
                assert lost["cost_usd"] >= unsure["reserve_usd"] > 0, lost
                approve(base, 5, status=409)
                reconciled = call(base, f"/api/compute/rentals/{lost['id']}/reconcile", method="POST",
                                  payload={"label": lost["label"], "confirmed_absent": True})
                assert reconciled["status"] == "reconciled" and "destroyed_ms" not in reconciled, reconciled
                CLOUD["create_status"] = 200

                # A redirect to another origin does not carry the key there.
                CLOUD["redirect_to"] = f"http://127.0.0.1:{elsewhere.server_address[1]}/v1/instances"
                _, moved = approve(base, 5)
                wait_until(lambda: CLOUD["elsewhere"], 20, "the redirect was not followed")
                assert all("x-api-key" not in headers for headers in CLOUD["elsewhere"]), CLOUD["elsewhere"]
                CLOUD["redirect_to"] = None
                # The other origin answered with an id this provider does not know: gone, so nothing is owed.
                wait_rental(base, moved["id"], {"destroyed"})

                # A person stops an instance that is still starting: it is destroyed, no session opens.
                CLOUD["ready_after"] = None
                play(base, "ask2", [tool("compute_request", host="gpu", reason="again", minutes=5)])
                _, slow = approve(base, 5)
                wait_until(lambda: "instance_id" in rental(base, slow["id"]), 20, "no instance id was stored")
                instance = rental(base, slow["id"])["instance_id"]
                stopped = call(base, f"/api/compute/rentals/{slow['id']}/stop", method="POST", payload={})
                assert stopped["status"] == "destroyed" and states()[instance] == "terminated", stopped
                assert call(base, "/api/compute")["sessions"][0]["status"] == "denied"

                # The server stops while an instance starts...
                _, interrupted = approve(base, 5)
                wait_until(lambda: "instance_id" in rental(base, interrupted["id"]), 20, "no instance id was stored")
                resumed_instance = rental(base, interrupted["id"])["instance_id"]

            # ...and after a restart it picks the instance up and opens the session.
            CLOUD["ready_after"] = 0
            with launch(binary, database) as base:
                running = wait_rental(base, interrupted["id"], {"running"})
                assert running["instance_id"] == resumed_instance, running
                session = call(base, "/api/compute")["sessions"][0]
                assert session["status"] == "active", session
                creates = [entry for entry in CLOUD["calls"] if entry["method"] == "POST"]
                assert len({json.dumps(entry["body"]) for entry in creates}) == len(creates), "an instance was created twice"

            # The server stops with a session open on a rented machine: after a restart the
            # rental is still held to its session, and ending it destroys the instance.
            with launch(binary, database) as base:
                assert rental(base, interrupted["id"])["status"] == "running"
                time.sleep(2.5)  # janitor passes do not destroy a machine whose session is open
                assert states()[resumed_instance] == "running"
                call(base, f"/api/compute/rentals/{interrupted['id']}/stop", method="POST", payload={})
                assert rental(base, interrupted["id"])["status"] == "destroyed" and states()[resumed_instance] == "terminated"
                assert set(states().values()) == {"terminated"}, states()

                # Every step is in the audit log, without the key.
                audit = call(base, "/api/audit?limit=200")["events"]
                summaries = " | ".join(event["summary"] for event in audit)
                for expected in ("Rental approved: 10 min at $0.6000/h", "Rented instance ready; session",
                                 "Rented instance destroyed; about $", "Rental did not start: the provider refused to create"):
                    assert expected in summaries, (expected, summaries)
                call(base, "/api/compute/providers/gpu", method="DELETE")
                call(base, "/api/compute/providers/gpu", method="DELETE", status=404)
                assert "gpu" not in {host["id"] for host in call(base, "/api/compute")["hosts"]}
                shown = json.dumps([call(base, "/api/compute/providers"), call(base, "/api/compute"), audit])
                version = sqlite3.connect(database).execute("PRAGMA user_version").fetchone()[0]
                assert version == 73, version
            assert API_KEY not in shown and private_key.splitlines()[1] not in shown and str(keys / "client_key") not in shown
            for path in tmp.glob("phase55.sqlite*"):
                stored = path.read_bytes()
                assert API_KEY.encode() not in stored and private_key.splitlines()[1].encode() not in stored, path.name
                assert str(keys).encode() not in stored, path.name
    finally:
        for server in (model, cloud, elsewhere):
            server.shutdown()
        if sshd:
            sshd.terminate()
        for name in ("REDDINGTON_AGENT_WORKSPACE", "P55_KEY_FILE", "P55_PROVIDER_KEY", "REDDINGTON_JANITOR_SECS"):
            os.environ.pop(name, None)
    print(json.dumps({"studio_phase55_gpu_rental": "passed"}))


if __name__ == "__main__":
    main()
