"""The joined list cannot exceed the row or encoded-byte limit."""
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step, transform


def merge(mode):
    return transform("joined", operation="merge_lists", array_path=["a"], other_path=["b"],
                     mode=mode, keys=["k"])


def main():
    with TemporaryDirectory() as folder, launch(test_binary(), Path(folder) / "p218.sqlite") as base:
        save(base, chain("p218-append", [merge("append")], schema=28))
        for payload in ({"a": [0] * 10000, "b": [1]}, {"a": [], "b": [0] * 10001}):
            run = run_to_end(base, "p218-append", payload)
            failed = step(run, "joined")
            assert failed["state"] == "dead_letter", failed
            assert "merge_lists would produce more than 10000 rows" in failed["failure"], failed
        run = run_to_end(base, "p218-append", {"a": [0] * 9999, "b": [1]})
        assert run["state"] == "succeeded", run["state"]
        result = step(run, "joined")["output"]
        assert len(result["a"]) == 10000 and result["a"][-1] == 1
        assert result["transform_count"] == {"in": 9999, "other": 1, "out": 10000}

        save(base, chain("p218-combine", [merge("combine")], schema=28))
        failed = step(run_to_end(base, "p218-combine", {
            "a": [{"k": 1, "text": "x" * 40000}], "b": [{"k": 1}, {"k": 1}]}), "joined")
        assert failed["state"] == "dead_letter", failed
        assert "merge_lists joined rows exceed 65536 bytes" in failed["failure"], failed

        # A linked chat uses the same queue and transform path. With a bounded
        # input, matching rows retain the old order and collision policy.
        data = {"a": [{"k": 1, "v": "first"}, {"k": 2}],
                "b": [{"k": 1, "v": "second"}, {"k": 1, "v": "third"}]}
        save(base, chain("p218-chat", [{"id": "data", "kind": "set", "fields": data},
                                      merge("enrich")], schema=28))
        thread = call(base, "/api/chat/sessions", method="POST", status=201, payload={
            "mode": "workflow", "workflow_id": "p218-chat", "title": "Join limits"})
        turn = call(base, f"/api/chat/sessions/{thread['id']}/messages", method="POST",
                    payload={"content": "Join"})
        linked = call(base, f"/api/runs/{turn['assistant']['run_id']}")
        assert linked["state"] == "succeeded", linked
        assert step(linked, "joined")["output"]["a"] == [
            {"k": 1, "v": "second"}, {"k": 1, "v": "third"}, {"k": 2}]
    print("phase 218 bounded merge lists and graph/chat smoke passed")


if __name__ == "__main__":
    main()
