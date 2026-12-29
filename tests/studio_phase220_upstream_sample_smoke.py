"""Opt-in structured input samples are scoped, bounded and masked."""
import json
import os
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step, transform

OPAQUE = "opaque" + "aB3d" * 8
DATA = {"customer": "Alice", "typed": {"count": 3, "missing": None, "ok": True},
        "password": "bluebird", "items": list(range(40)), "opaque": OPAQUE,
        "dictionary": {OPAQUE: "fixture-private"}}


def main():
    with TemporaryDirectory() as folder, launch(test_binary(), Path(folder) / "p220.sqlite") as base:
        workflow = chain("p220-sample", [
            {"id": "produce", "kind": "set", "fields": DATA},
            transform("compose", operation="template", output_field="reply", template="Hello {{$node.produce.customer}}"),
            {"id": "tail", "kind": "set", "fields": {"tail": True}},
        ])
        workflow["name"] = "Structured sample"
        for index, node in enumerate(workflow["nodes"]):
            node["position"] = {"x": 80 + 280 * index, "y": 160}
        save(base, workflow)
        endpoint = "/api/workflows/p220-sample/nodes/compose/upstream-sample"
        absent = call(base, endpoint + "?source_node=produce")
        assert absent["source"] == "none" and absent["sample"] is None, absent
        run = run_to_end(base, workflow["id"], {"trigger_only": [False, 7]})
        assert step(run, "compose")["output"]["reply"] == "Hello Alice", run
        trigger = call(base, endpoint)
        assert trigger["source_node"] is None and trigger["sample"] == {"trigger_only": [False, 7]}, trigger
        recorded = call(base, endpoint + "?workspace_id=default&source_node=produce")
        result = recorded["sample"]
        assert recorded["source"] == "run" and recorded["redacted"] and recorded["truncated"], recorded
        assert result["typed"] == DATA["typed"] and result["items"] == list(range(16)), result
        assert result["opaque"] == result["password"] == "***" and result["dictionary"] == {}, result
        assert not any(word in json.dumps(recorded) for word in (OPAQUE, "bluebird", "fixture-private"))
        assert len(json.dumps(result, ensure_ascii=False, separators=(",", ":")).encode()) <= 16384
        for invalid in ("tail", "compose", "missing"):
            call(base, endpoint + "?source_node=" + invalid, status=404)
        call(base, endpoint + "?workspace_id=other-space&source_node=produce", status=400)
        catalog = call(base, endpoint.replace("upstream-sample", "upstream-fields"))
        assert "sample" not in catalog and all("sample" not in node for node in catalog["upstream_nodes"])
        subprocess.run(
            ["node", str(Path(__file__).resolve().parent / "e2e/phase220_upstream_sample.cjs")],
            check=True, timeout=90, env={**os.environ, "REDDINGTON_SAMPLE_BASE": base,
                                        "REDDINGTON_SAMPLE_OPAQUE": OPAQUE},
        )
        thread = call(base, "/api/chat/sessions", method="POST", status=201,
                      payload={"mode": "workflow", "workflow_id": workflow["id"]})
        turn = call(base, f"/api/chat/sessions/{thread['id']}/messages", method="POST",
                    payload={"content": "Evaluate"})
        linked = call(base, f"/api/runs/{turn['assistant']['run_id']}")
        assert step(linked, "compose")["output"]["reply"] == "Hello Alice", linked
        pinned = chain("p220-pinned", [{"id": "produce", "kind": "set", "fields": {},
                                         "pin_enabled": True, "pinned_output": {"ready": True}},
                                        transform("compose", operation="template", output_field="reply", template="ok")])
        save(base, pinned)
        sample = call(base, "/api/workflows/p220-pinned/nodes/compose/upstream-sample?source_node=produce")
        assert sample["source"] == "pinned" and sample["sample"] == {"ready": True}, sample
    print("phase 220 structured sample API/browser/graph/chat smoke passed")


if __name__ == "__main__":
    main()
