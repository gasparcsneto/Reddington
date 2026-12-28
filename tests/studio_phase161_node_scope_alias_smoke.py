"""Explicit node references cannot be supplied by same-named input fields."""
import json
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step


def verify(run):
    assert run["state"] == "succeeded", run
    rendered = step(run, "render")["output"]["rendered"]
    assert rendered == "{{$node.later.marker}} / absent / actual / spoof", rendered


def main():
    with TemporaryDirectory() as folder, launch(test_binary(), Path(folder) / "phase161.sqlite") as base:
        graph = chain("p161-node-scope", [
            {"id": "prior", "kind": "set", "fields": {
                "marker": "actual", "later": {"marker": "spoof"},
            }},
            {"id": "render", "kind": "transform", "transform": {
                "operation": "template",
                "template": "{{$node.later.marker}} / {{$node.later.marker | default: 'absent'}} / {{$node.prior.marker}} / {{input.later.marker}}",
                "output_field": "rendered",
            }},
            {"id": "later", "kind": "set", "fields": {"marker": "earlier-run"}},
        ], schema=32)
        save(base, graph)
        verify(run_to_end(base, "p161-node-scope", {"prompt": "first"}))
        verify(run_to_end(base, "p161-node-scope", {"prompt": "second"}))
        thread = call(base, "/api/chat/sessions", method="POST", status=201,
                      payload={"mode": "workflow", "workflow_id": "p161-node-scope"})
        turn = call(base, f"/api/chat/sessions/{thread['id']}/messages", method="POST",
                    payload={"content": "third"})
        verify(call(base, f"/api/runs/{turn['assistant']['run_id']}"))
    print(json.dumps({"studio_phase161_node_scope_alias": "passed"}))


if __name__ == "__main__":
    main()
