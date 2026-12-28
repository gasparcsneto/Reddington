"""Cache expressions must never use another run's node output."""
import json
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step


def verify(run, prompt):
    assert run["state"] == "succeeded", run
    result = step(run, "cache")["output"]
    assert result["stored"], result
    assert result["cache_key"] == f"current/{prompt}/" + "{{later.marker}}", result
    assert "previous-run-only" not in json.dumps(result)
    assert "$node" not in result and "prior" not in result


def main():
    with TemporaryDirectory() as folder, launch(test_binary(), Path(folder) / "phase147.sqlite") as base:
        graph = chain("p147-cache", [
            {"id": "prior", "kind": "set", "fields": {"local": "current"}},
            {"id": "cache", "kind": "cache", "cache": {
                "mode": "set", "namespace": "phase147", "ttl_seconds": 3600,
                "key_template": "{{prior.local}}/{{trigger.prompt}}/{{later.marker}}",
                "value_template": "seen={{later.marker}}",
            }},
            {"id": "later", "kind": "set", "fields": {"marker": "previous-run-only"}},
        ], schema=24)
        save(base, graph)
        verify(run_to_end(base, "p147-cache", {"prompt": "first"}), "first")
        verify(run_to_end(base, "p147-cache", {"prompt": "second"}), "second")
        thread = call(base, "/api/chat/sessions", method="POST", status=201,
                      payload={"mode": "workflow", "workflow_id": "p147-cache"})
        turn = call(base, f"/api/chat/sessions/{thread['id']}/messages", method="POST",
                    payload={"content": "third"})
        verify(call(base, f"/api/runs/{turn['assistant']['run_id']}"), "third")
        entries = call(base, "/api/cache?namespace=phase147")["entries"]
        assert len(entries) == 3, entries
        assert all(item["value"] == "seen={{later.marker}}" for item in entries), entries
    print(json.dumps({"studio_phase147_cache_run_scope": "passed"}))


if __name__ == "__main__":
    main()
