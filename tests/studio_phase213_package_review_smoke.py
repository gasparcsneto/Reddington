"""Fence inspected package mappings against edits and stale responses."""
import json
import os
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step


def main():
    with TemporaryDirectory() as folder:
        with launch(test_binary(), Path(folder) / "source.sqlite") as base:
            packages = []
            for name in ("first", "second"):
                ident = "p213-" + name
                save(base, chain(ident, [{"id": "answer", "kind": "set", "fields": {"answer": name}}]))
                packages.append(call(base, "/api/packages/export", method="POST",
                                     payload={"id": ident + "-kit", "name": ident, "workflow_ids": [ident]}))
        first, second = packages
        with launch(test_binary(), Path(folder) / "target.sqlite") as base:
            old = call(base, "/api/packages/inspect", method="POST", payload={"package": first})
            new = call(base, "/api/packages/inspect", method="POST", payload={"package": second})
            old_hash = old["package"]["sha256"]
            new_hash = new["package"]["sha256"]
            assert old_hash != new_hash
            for dry_run in (True, False):
                refused = call(base, "/api/packages/import", method="POST", status=409,
                               payload={"package": second, "expected_sha256": old_hash, "dry_run": dry_run})
                assert "changed since inspection" in refused["message"], refused
            assert not call(base, "/api/packages")["packages"]
            call(base, "/api/workflows/p213-first", status=404)
            call(base, "/api/workflows/p213-second", status=404)
            subprocess.run(
                ["node", str(Path(__file__).resolve().parent / "e2e/phase213_package_review.cjs")],
                env={**os.environ, "REDDINGTON_PACKAGE_REVIEW": json.dumps({
                    "base": base, "first": json.dumps(first), "second": json.dumps(second),
                    "secondHash": new_hash})},
                timeout=90, check=True)
            assert not call(base, "/api/packages")["packages"]
            call(base, "/api/workflows/p213-second", status=404)
            result = call(base, "/api/packages/import", method="POST",
                          payload={"package": second, "expected_sha256": new_hash})
            assert not result["blocking"], result
            workflow = call(base, "/api/workflows/p213-second")["workflow"]
            if workflow["permission_mode"] != "full_access":
                workflow["id"] = "p213-run"
                workflow["permission_mode"] = "full_access"
                save(base, workflow)
            run = run_to_end(base, workflow["id"], {})
            assert run["state"] == "succeeded", run
            assert step(run, "answer")["output"]["answer"] == "second"
            thread = call(base, "/api/chat/sessions", method="POST", status=201,
                          payload={"mode": "workflow", "workflow_id": workflow["id"], "title": "Reviewed package"})
            turn = call(base, f"/api/chat/sessions/{thread['id']}/messages",
                        method="POST", payload={"content": "Answer"})
            linked = call(base, f"/api/runs/{turn['assistant']['run_id']}")
            assert linked["state"] == "succeeded", linked
            assert step(linked, "answer")["output"]["answer"] == "second"
    print("phase 213 reviewed package fence and graph/chat execution passed")


if __name__ == "__main__":
    main()
