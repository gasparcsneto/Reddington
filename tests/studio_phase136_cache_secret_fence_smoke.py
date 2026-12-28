"""Reject cache credential-shaped values and mask legacy rows in the API."""
import hashlib
import json
import sqlite3
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save

KEY = "sk-" + "f6G2" * 6
HASH = hashlib.sha256(KEY.encode()).hexdigest()


def binding(mode, key="clean", value="{{input.absent}}"):
    return {"mode": mode, "namespace": "phase136", "key_template": key,
            "value_template": value, "ttl_seconds": 0}


def graph(name, mode, key="clean"):
    return chain(name, [{"id": "cache", "kind": "cache", "cache": binding(mode, key)}], schema=24)


def no_secret(response):
    encoded = json.dumps(response)
    assert KEY[3:] not in encoded, "credential-shaped fixture reached cache response"
    assert HASH not in encoded, "legacy secret key hash reached cache response"


def main():
    with TemporaryDirectory() as folder:
        database = Path(folder) / "p136.sqlite"
        with launch(test_binary(), database) as base:
            refused = call(base, "/api/nodes/cache/test", method="POST", status=400, payload={
                **binding("set"), "input": {"nested": {KEY: "value"}}, "apply": True,
            })
            no_secret(refused)
            assert not call(base, "/api/cache?namespace=phase136")["entries"]
            save(base, graph("p136-write", "set"))
            # Long key shapes are now refused at run admission (Phase 181-R).
            # Keep exercising the downstream fallback cache guard with a short shape.
            run = run_to_end(base, "p136-write", {"nested": {"note": "sk-example"}})
            assert run["state"] == "dead_letter", "credential-shaped fallback cache value was accepted"
            with sqlite3.connect(database) as db:
                assert db.execute("SELECT count(*) FROM workspace_cache WHERE namespace='phase136'").fetchone() == (0,)
                for ident, key, value in [
                    ("legacy-value", "old", {"nested": {KEY: "value"}}),
                    ("legacy-key", KEY, "plain"),
                ]:
                    db.execute("""INSERT INTO workspace_cache
                        (id,workspace_id,namespace,cache_key,key_hash,value_json,ttl_seconds,expires_at,
                        hit_count,created_at,updated_at) VALUES(?,?,?,?,?,?,0,NULL,0,1,1)""",
                        (ident, "default", "phase136", key, hashlib.sha256(key.encode()).hexdigest(), json.dumps(value)))

            listed = call(base, "/api/cache?namespace=phase136")
            no_secret(listed)
            entries = {row["id"]: row for row in listed["entries"]}
            assert entries["legacy-value"]["value"] == entries["legacy-value"]["value_preview"] == "***"
            assert entries["legacy-key"]["cache_key"] == entries["legacy-key"]["key_hash"] == "***"
            save(base, graph("p136-read", "get", "old"))
            run = run_to_end(base, "p136-read", {})
            assert run["state"] == "dead_letter"
            no_secret(run)
            thread = call(base, "/api/chat/sessions", method="POST", status=201, payload={
                "mode": "workflow", "workflow_id": "p136-read", "title": "Legacy cache fence",
            })
            turn = call(base, f"/api/chat/sessions/{thread['id']}/messages", method="POST",
                        payload={"content": "Read the cache"})
            run = call(base, f"/api/runs/{turn['assistant']['run_id']}")
            assert run["state"] == "dead_letter"
            no_secret([turn, run])
            for mode in ("get", "invalidate"):
                refused = call(base, "/api/nodes/cache/test", method="POST", status=400, payload={
                    **binding(mode, "{{input.topic}}"), "input": {"topic": KEY}, "apply": True,
                })
                no_secret(refused)
            with sqlite3.connect(database) as db:
                assert db.execute("SELECT sum(hit_count) FROM workspace_cache WHERE namespace='phase136'").fetchone() == (0,)
            for ident in ("legacy-value", "legacy-key"):
                removed = call(base, f"/api/cache/{ident}", method="DELETE")
                no_secret(removed)
            assert not call(base, "/api/cache?namespace=phase136")["entries"]
    print(json.dumps({"studio_phase136_cache_secret_fence": "passed"}))


if __name__ == "__main__":
    main()
