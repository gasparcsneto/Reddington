"""Security gate for member management: parallel CLI writers lose nothing, a
removed member's open stream ends, and every attempt is in the audit log with
its actor and outcome."""

import json
import os
import subprocess
import sys
import threading
import time
from http.server import ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.request import Request, urlopen

from server_harness import launch, test_binary
from studio_phase44_streaming_nodes_smoke import Handler, STATS
from studio_phase47_members_smoke import add, call, roles, sign_in


def stream_until_closed(base, token, run_id, seen, closed):
    """Reads a run's token stream and notes when the server ends it."""
    request = Request(f"{base}/api/runs/{run_id}/tokens/stream",
                      headers={"Accept": "text/event-stream", "Authorization": f"Bearer {token}"})
    try:
        with urlopen(request, timeout=60) as response:
            for raw in response:
                line = raw.decode().strip()
                if line.startswith("event:"):
                    seen.append((line[6:].strip(), time.monotonic()))
    except OSError:
        pass
    closed.append(time.monotonic())


def main():
    binary = test_binary()
    mock = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    mock_base = f"http://127.0.0.1:{mock.server_address[1]}"
    with TemporaryDirectory() as tmp:
        auth = Path(tmp) / "members.json"
        os.environ["REDDINGTON_AUTH_FILE"] = str(auth)
        try:
            tokens = {"olga": add(binary, "olga", "owner"), "vera": add(binary, "vera", "viewer")}

            # Eight CLI processes add members at the same instant: all eight are kept.
            writers = [subprocess.Popen([str(binary), "auth-entry", f"m{index}", "editor", "--write"],
                                        stdout=subprocess.PIPE, stderr=subprocess.PIPE) for index in range(8)]
            assert [writer.wait(timeout=30) for writer in writers] == [0] * 8
            for writer in writers:
                writer.stdout.close()
                writer.stderr.close()
            kept = {entry["id"] for entry in json.loads(auth.read_text())}
            assert kept == {"olga", "vera", *(f"m{index}" for index in range(8))}, kept
            assert not list(Path(tmp).glob("members.json.tmp-*"))

            with launch(binary, Path(tmp) / "phase50.sqlite") as base:
                olga = sign_in(base, "olga", tokens["olga"])
                vera = sign_in(base, "vera", tokens["vera"])
                call(base, "/api/model-providers", token=olga, method="POST", status=201, payload={
                    "id": "p50-slow", "name": "p50-slow", "kind": "openai_compatible", "classification": "standard",
                    "locality": "local", "model_id": "slow-model", "base_url": f"{mock_base}/v1", "enabled": True})
                call(base, "/api/workflows", token=olga, method="POST", status=201, payload={"expected_revision": None, "workflow": {
                    "schema_version": 26, "id": "p50-slow", "name": "p50-slow", "permission_mode": "full_access",
                    "nodes": [{"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
                              {"id": "ask", "kind": "llm", "model": {"provider_id": "p50-slow", "prompt": "Say hello"}}],
                    "edges": [{"from": "start", "from_port": "main", "to": "ask", "to_port": "main"}]}})
                run_id, _ = call(base, "/api/runs", token=olga, method="POST", status=202,
                                 payload={"workflow_id": "p50-slow", "input": {}})
                run_id = run_id["run_id"]

                # A viewer is watching the run when the owner removes them: the stream ends at once,
                # while the owner's own stream of the same run keeps going.
                seen, closed, owner_seen, owner_closed = [], [], [], []
                threading.Thread(target=stream_until_closed, args=(base, vera, run_id, seen, closed), daemon=True).start()
                threading.Thread(target=stream_until_closed, args=(base, olga, run_id, owner_seen, owner_closed), daemon=True).start()
                deadline = time.monotonic() + 15
                while (len(seen) < 3 or len(owner_seen) < 3) and time.monotonic() < deadline:
                    time.sleep(0.05)
                assert len(seen) >= 3 and len(owner_seen) >= 3, (seen, owner_seen)
                removed_at = time.monotonic()
                call(base, "/api/access/members/vera", token=olga, method="DELETE")
                deadline = time.monotonic() + 5
                while not closed and time.monotonic() < deadline:
                    time.sleep(0.02)
                assert closed and closed[0] - removed_at < 2.0, ("the removed member's stream stayed open", closed, removed_at)
                assert "end" not in [name for name, _ in seen], seen
                late = [name for name, at in seen if at > removed_at + 1.0]
                assert not late, ("events reached a removed member", late)
                time.sleep(0.6)
                assert not owner_closed and owner_seen[-1][1] > removed_at, "the owner's stream was cut too"
                call(base, "/api/access", token=vera, status=401)
                call(base, f"/api/runs/{run_id}/cancel", token=olga, method="POST", payload={})

                # Refused attempts are recorded with who tried and why; applied ones with before and after.
                call(base, "/api/access/members/olga", token=olga, method="DELETE", status=400)
                call(base, "/api/access/members/ghost", token=olga, method="PATCH", payload={"role": "editor"}, status=404)
                call(base, "/api/access/members/m1", token=olga, method="PATCH", payload={"role": "admin"}, status=400)
                call(base, "/api/access/members/m1", token=olga, method="PATCH", payload={"role": "viewer"})
                events, raw = call(base, "/api/audit?limit=100", token=olga)
                members = {(e["entity_id"], e["metadata_json"].get("change"), e["metadata_json"].get("outcome")): e
                           for e in events["events"] if e["entity_id"].startswith("member:")}
                for key in (("member:vera", "remove", "applied"), ("member:olga", "remove", "refused"),
                            ("member:ghost", "role", "refused"), ("member:m1", "role", "refused"),
                            ("member:m1", "role", "applied")):
                    assert key in members, (key, sorted(members))
                    entry = members[key]
                    assert entry["actor"] == "olga" and entry["actor_role"] == "owner", entry
                    assert entry["metadata_json"]["actor"] == "olga", entry
                applied = members[("member:m1", "role", "applied")]
                assert (applied["metadata_json"]["from_role"], applied["metadata_json"]["to_role"]) == ("editor", "viewer"), applied
                assert "your own membership" in members[("member:olga", "remove", "refused")]["summary"]
                assert not [value for value in tokens.values() if value in raw], "a token reached the audit log"
                listed, _ = call(base, "/api/access/members", token=olga)
                assert roles(listed)["m1"] == "viewer" and "vera" not in roles(listed), listed
        finally:
            del os.environ["REDDINGTON_AUTH_FILE"]
            mock.shutdown()
    print(json.dumps({"studio_phase50_identity_gate": "passed", "provider_aborted": STATS["aborted"]}))


if __name__ == "__main__":
    sys.exit(main())
