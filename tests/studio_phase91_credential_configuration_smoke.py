"""Credential configuration checks never claim vendor authentication or send secrets."""
import json
import os
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase32_api_smoke import call


class Capture(BaseHTTPRequestHandler):
    seen = []

    def do_GET(self):
        self.seen.append(self.path)
        self.send_response(200)
        self.end_headers()

    do_POST = do_GET

    def log_message(self, *_):
        pass


def main():
    name = "PHASE91_LOCAL_CREDENTIAL"
    value = "phase ninety one sample value"
    old = os.environ.get(name)
    os.environ[name] = value
    server = ThreadingHTTPServer(("127.0.0.1", 0), Capture)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        with TemporaryDirectory() as directory, launch(test_binary(), Path(directory) / "p91.sqlite") as base:
            for identity, env_name, url, ready in (
                ("p91-configured", name, "https://example.com", True),
                ("p91-missing", "PHASE91_MISSING_CREDENTIAL", "https://example.com", False),
                ("p91-blocked", name, f"http://127.0.0.1:{server.server_port}/probe", True),
            ):
                call(base, "/api/credentials", method="POST", status=201, payload={
                    "id": identity, "name": identity, "kind": "bearer_token",
                    "env_var_name": env_name, "base_url": url,
                })
                report = call(base, f"/api/credentials/{identity}/test", method="POST", payload={})
                assert report["ready"] is ready and report["ok"] is ready, report
                assert report["check_scope"] == "configuration_only", report
                assert report["remote_verified"] is False, report
                assert "No remote authentication was attempted" in report["message"], report
                assert value not in json.dumps(report), report
                if identity == "p91-blocked":
                    assert report["base_url_status"] == "ssrf_blocked", report
                    assert "blocked" in report["message"], report
            assert not Capture.seen, Capture.seen
    finally:
        if old is None:
            os.environ.pop(name, None)
        else:
            os.environ[name] = old
        server.shutdown()
        server.server_close()
    print("phase 91 credential configuration smoke passed")


if __name__ == "__main__":
    main()
