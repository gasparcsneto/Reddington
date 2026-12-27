"""Uncertain GPU creation remains a durable, charged estimate until owner attestation.

No GPU, real provider, or SSH server is contacted: the stub creates a record
but deliberately does not return its instance ID.
"""
import getpass
import json
import os
import subprocess
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import Request, urlopen
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase54_ssh_compute_smoke import call, keygen, wait_until


class Provider(BaseHTTPRequestHandler):
    calls = []
    instances = {}
    response = 503

    def log_message(self, *_):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.calls.append(body)
        self.instances[body["name"]] = "exists"
        encoded = b'{"data": {"status": "unknown"}}'
        self.send_response(self.response)
        self.send_header("Content-Length", str(len(encoded)))
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(encoded)


def main():
    binary = test_binary()
    cloud = ThreadingHTTPServer(("127.0.0.1", 0), Provider)
    threading.Thread(target=cloud.serve_forever, daemon=True).start()
    try:
        with TemporaryDirectory() as temporary:
            root = Path(temporary)
            keygen(root / "client")
            database = root / "phase95.sqlite"
            os.environ.update({"P95_KEY": "not-a-real-provider-key", "P95_SSH": str(root / "client"),
                               "REDDINGTON_JANITOR_SECS": "1"})
            draft = {
                "id": "gpu", "name": "Uncertain cloud", "api_key_env": "P95_KEY",
                "auth_header": "X-Api-Key", "auth_prefix": "",
                "manifest": {
                    "base_url": f"http://127.0.0.1:{cloud.server_address[1]}",
                    "create": {"method": "POST", "path": "/v1/instances", "body": {"name": "{{name}}"}},
                    "status": {"method": "GET", "path": "/v1/instances/{{id}}"},
                    "destroy": {"method": "DELETE", "path": "/v1/instances/{{id}}"},
                    "id_path": "data.id", "state_path": "data.status",
                    "ready_values": ["running"], "gone_values": ["terminated"],
                    "host_path": "data.host", "port_path": "data.port",
                    "poll_seconds": 1, "start_minutes": 2},
                "hourly_usd": 0.6, "max_session_usd": 0.5, "max_month_usd": 5.0,
                "username": getpass.getuser(), "identity_file_env": "P95_SSH",
                "workdir": str(root / "remote"), "max_minutes": 120, "idle_minutes": 30,
                "allow_private_hosts": True,
            }
            def approve(base, status=200):
                card = call(base, "/api/compute/providers/gpu/quote?minutes=5")
                return call(base, "/api/compute/rentals", method="POST", status=status,
                            payload={"provider_id": "gpu", "minutes": 5, "accept_usd": card["max_usd"]})

            def inspect(base, rental):
                return next(x for x in call(base, "/api/compute/providers")["rentals"] if x["id"] == rental)

            def check_blocked(base, record):
                approve(base, 409)
                call(base, "/api/compute/providers", method="POST", status=409, payload=draft)
                call(base, "/api/compute/providers/gpu", method="DELETE", status=409)
                call(base, f"/api/compute/rentals/{record['id']}/stop", method="POST", status=409, payload={})

            with launch(binary, database) as base:
                call(base, "/api/compute/providers", method="POST", payload=draft)
                first = approve(base)
                wait_until(lambda: inspect(base, first["id"])["status"] == "unconfirmed", 20, "no uncertain state")
                record = inspect(base, first["id"])
                assert record["cost_usd"] >= record["reserve_usd"] > 0, record
                assert record["label"] in Provider.instances and "instance_id" not in record
                check_blocked(base, record)
                assert len(Provider.calls) == 1
            with launch(binary, database) as base:
                record = inspect(base, first["id"])
                assert record["status"] == "unconfirmed", record
                check_blocked(base, record)
                path = f"/api/compute/rentals/{record['id']}/reconcile"
                call(base, path, method="POST", status=400,
                     payload={"label": record["label"], "confirmed_absent": False})
                call(base, path, method="POST", status=409,
                     payload={"label": "wrong", "confirmed_absent": True})
                # Simulate the person checking and deleting the instance in the provider's console.
                del Provider.instances[record["label"]]
                ended = call(base, path, method="POST",
                             payload={"label": record["label"], "confirmed_absent": True})
                assert ended["status"] == "reconciled" and "destroyed_ms" not in ended, ended
                assert ended["reconciled_by"] and ended["reconciled_ms"] and ended["cost_usd"] >= record["reserve_usd"]
                Provider.response = 200  # success HTTP, but no id
                second = approve(base)
                wait_until(lambda: inspect(base, second["id"])["status"] == "unconfirmed", 20, "missing id not fenced")
                assert len(Provider.calls) == 2
                assert inspect(base, second["id"])["cost_usd"] >= second["reserve_usd"]
            # Authenticate as an editor and an owner against the same durable row.
            members, tokens = [], {}
            for principal, role in (("owner", "owner"), ("editor", "editor")):
                result = json.loads(subprocess.run([str(binary), "auth-entry", principal, role],
                                                   check=True, capture_output=True, text=True).stdout)
                members.append(result["entry"])
                tokens[principal] = result["token"]
            auth = root / "auth.json"
            auth.touch(mode=0o600)
            auth.write_text(json.dumps(members))
            os.environ["REDDINGTON_AUTH_FILE"] = str(auth)
            try:
                with launch(binary, database) as base:
                    path = f"/api/compute/rentals/{second['id']}/reconcile"
                    payload = {"label": second["label"], "confirmed_absent": True}
                    del Provider.instances[second["label"]]
                    for principal, expected in (("editor", 403), ("owner", 200)):
                        session = call(base, "/api/session", method="POST",
                                       payload={"id": principal, "token": tokens[principal]})["token"]
                        request = Request(base + path, json.dumps(payload).encode(),
                                          {"Content-Type": "application/json", "Authorization": "Bearer " + session},
                                          method="POST")
                        try:
                            response = urlopen(request, timeout=20)
                        except HTTPError as error:
                            response = error
                        with response:
                            assert response.status == expected, (principal, response.status, response.read())
                            if expected == 200:
                                done = json.loads(response.read())
                                assert done["reconciled_by"] == "owner" and done["status"] == "reconciled"
            finally:
                del os.environ["REDDINGTON_AUTH_FILE"]
    finally:
        cloud.shutdown()
    print("phase 95 uncertain create reconciliation smoke passed")


if __name__ == "__main__":
    main()
