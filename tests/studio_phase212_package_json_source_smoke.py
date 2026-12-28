"""Hash-valid packages must not contain ambiguous raw JSON object keys."""
import json
import os
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step


def raw_refusal(base, path, body):
    request = Request(base + path, body.encode(),
                      {"Content-Type": "application/json"}, method="POST")
    try:
        with urlopen(request, timeout=20) as response:
            raise AssertionError(("unexpected success", response.status))
    except HTTPError as error:
        assert error.code == 400, error.code
        result = json.loads(error.read())
        assert "duplicate JSON object key" in result["message"], result
        assert "private-label" not in result["message"], result


def main():
    with TemporaryDirectory() as folder:
        with launch(test_binary(), Path(folder) / "source.sqlite") as base:
            save(base, chain("p212-source", [{"id": "answer", "kind": "set",
                                            "fields": {"answer": "phase212-answer"}}]))
            package = call(base, "/api/packages/export", method="POST", payload={
                "id": "p212-kit", "name": "Phase 212", "workflow_ids": ["p212-source"]})
        valid = json.dumps(package)
        # The last value matches the original canonical export; its digest is
        # therefore still valid if the parser silently ignores the first key.
        invalid = '{"name":"misleading",'+valid[1:]
        escaped = '{"\\u006eame":"misleading",'+valid[1:]
        with launch(test_binary(), Path(folder) / "target.sqlite") as base:
            for path, extra in (("/api/packages/inspect", {}),
                                ("/api/packages/import", {"dry_run": True}),
                                ("/api/packages/import", {"dry_run": False})):
                for bad in (invalid, escaped):
                    reply = call(base, path, method="POST", status=400,
                                 payload={"package": bad, **extra})
                    assert "duplicate JSON object key" in reply["message"], reply
                    envelope = '{"package":'+bad
                    if extra:
                        envelope += ', "dry_run":'+json.dumps(extra["dry_run"])
                    raw_refusal(base, path, envelope+'}')
                raw_refusal(base, path, '{"package":'+valid+', "private-label":1, "private-label":2}')
            assert not call(base, "/api/packages")["packages"]
            call(base, "/api/workflows/p212-source", status=404)
            a = call(base, "/api/packages/inspect", method="POST", payload={"package": package})
            b = call(base, "/api/packages/inspect", method="POST", payload={"package": valid})
            assert a == b, (a, b)
            subprocess.run(
                ["node", str(Path(__file__).resolve().parent / "e2e/phase212_package_json_source.cjs")],
                env={**os.environ, "REDDINGTON_PACKAGE_JSON_SOURCE": json.dumps({
                    "base": base, "valid": valid, "invalid": invalid})},
                timeout=90, check=True)
            assert not call(base, "/api/packages")["packages"]
            call(base, "/api/workflows/p212-source", status=404)
            result = call(base, "/api/packages/import", method="POST", payload={"package": valid})
            assert not result["blocking"], result
            assert call(base, "/api/packages")["packages"][0]["id"] == "p212-kit"
            workflow = call(base, "/api/workflows/p212-source")["workflow"]
            if workflow["permission_mode"] != "full_access":
                workflow["permission_mode"] = "full_access"
                workflow["id"] = "p212-run"
                save(base, workflow)
            run = run_to_end(base, workflow["id"], {})
            assert run["state"] == "succeeded", run
            assert step(run, "answer")["output"]["answer"] == "phase212-answer"
            thread = call(base, "/api/chat/sessions", method="POST", status=201,
                          payload={"mode": "workflow", "workflow_id": workflow["id"], "title": "Imported package"})
            turn = call(base, f"/api/chat/sessions/{thread['id']}/messages",
                        method="POST", payload={"content": "Answer"})
            linked = call(base, f"/api/runs/{turn['assistant']['run_id']}")
            assert linked["state"] == "succeeded", linked
            assert step(linked, "answer")["output"]["answer"] == "phase212-answer"
    print("phase 212 package duplicate rejection and graph/chat execution passed")


if __name__ == "__main__":
    main()
