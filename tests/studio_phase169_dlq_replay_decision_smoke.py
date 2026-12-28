"""DLQ settlement does not reverse a later operator dismissal or deletion."""
import json
import threading
from concurrent.futures import ThreadPoolExecutor
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, transform


REACHED = threading.Event()
RELEASE = threading.Event()


class Stub(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        REACHED.set()
        if not RELEASE.wait(10):
            self.send_error(503)
            return
        body = b'{"done":true}'
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def main():
    mock = ThreadingHTTPServer(("127.0.0.1", 0), Stub)
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    try:
        with TemporaryDirectory() as folder, launch(test_binary(), Path(folder) / "phase169.sqlite") as base:
            flow_id = "p169-replay"
            save(base, chain(flow_id, [
                transform("work", operation="stop_error", template="deliberate fixture failure"),
            ]))
            entries = []
            for _ in range(3):
                failed = run_to_end(base, flow_id, {})
                assert failed["state"] == "dead_letter", failed
                entries.append(f"dlq-{failed['run_id']}")
            call(base, "/api/workflows", method="POST", status=201, payload={
                "expected_revision": 1,
                "workflow": chain(flow_id, [
                    {"id": "work", "kind": "http", "http": {
                        "method": "GET",
                        "url": f"http://127.0.0.1:{mock.server_address[1]}/work",
                        "allow_private_hosts": True, "timeout_ms": 10000,
                    }},
                ]),
            })
            with ThreadPoolExecutor(max_workers=1) as executor:
                for entry, decision in zip(entries, ("open", "dismissed", "deleted")):
                    path = f"/api/dlq/{entry}"
                    assert call(base, path)["status"] == "open"
                    REACHED.clear()
                    RELEASE.clear()
                    replay = executor.submit(call, base, path + "/replay", method="POST", payload={})
                    try:
                        assert REACHED.wait(8), "replay did not reach local stub"
                        if decision == "dismissed":
                            before = call(base, path + "/dismiss", method="POST")
                            assert before["status"] == "dismissed", before
                        elif decision == "deleted":
                            call(base, path, method="DELETE", status=204)
                    finally:
                        RELEASE.set()
                    result = replay.result(timeout=20)
                    assert result["ok"] and result["state"] == "succeeded", result
                    assert call(base, f"/api/runs/{result['run_id']}")["state"] == "succeeded"
                    if decision == "open":
                        row = call(base, path)
                        assert row["status"] == "replayed" and row["replayed_run_id"] == result["run_id"], row
                    elif decision == "dismissed":
                        assert call(base, path) == before
                    else:
                        call(base, path, status=404)
                        listing = call(base, "/api/dlq")
                        assert all(row["id"] != entry for row in listing["entries"]), listing
    finally:
        RELEASE.set()
        mock.shutdown()
        mock.server_close()
    print(json.dumps({"studio_phase169_dlq_replay_decision": "passed"}))


if __name__ == "__main__":
    main()
