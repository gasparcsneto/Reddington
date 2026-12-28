"""Cache-specific trigger aliases must resolve only once in all Studio paths."""
import json
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step

LITERAL = "{{input.marker}}"
INPUT = {"webhook": {"body": {"topic": LITERAL}}, "marker": "expanded"}


def node(node_id, mode):
    return {"id": node_id, "kind": "cache", "cache": {
        "mode": mode, "namespace": "phase135",
        "key_template": "{{trigger.body.topic}}",
        "value_template": "{{trigger.body.topic}}", "ttl_seconds": 3600,
    }}


def verify(run):
    assert run["state"] == "succeeded", run
    stored = step(run, "store")["output"]
    found = step(run, "lookup")["output"]
    assert stored["cache_key"] == LITERAL and stored["stored"], stored
    assert found["cache_key"] == LITERAL and found["hit"] and found["value"] == LITERAL, found


def main():
    with TemporaryDirectory() as folder, launch(test_binary(), Path(folder) / "p135.sqlite") as base:
        preview = call(base, "/api/nodes/cache/test", method="POST", payload={
            **node("preview", "set")["cache"], "input": INPUT,
        })
        assert preview["cache_key"] == LITERAL and preview["test_mode"] == "preview", preview
        assert not call(base, "/api/cache?namespace=phase135")["entries"]

        graph = chain("p135-cache", [node("store", "set"), node("lookup", "get")], schema=24)
        save(base, graph)
        verify(run_to_end(base, "p135-cache", INPUT))

        chat_graph = chain("p135-chat", [
            {"id": "data", "kind": "set", "fields": INPUT},
            node("store", "set"), node("lookup", "get"),
        ], schema=24)
        save(base, chat_graph)
        thread = call(base, "/api/chat/sessions", method="POST", status=201, payload={
            "mode": "workflow", "workflow_id": "p135-chat", "title": "Cache literal data",
        })
        turn = call(base, f"/api/chat/sessions/{thread['id']}/messages", method="POST",
                    payload={"content": "Evaluate"})
        verify(call(base, f"/api/runs/{turn['assistant']['run_id']}"))
        entries = call(base, "/api/cache?namespace=phase135")["entries"]
        assert len(entries) == 1 and entries[0]["cache_key"] == LITERAL and entries[0]["value"] == LITERAL, entries
    print(json.dumps({"studio_phase135_cache_single_pass": "passed"}))


if __name__ == "__main__":
    main()
