"""Passive catalog previews mask opaque fixtures under sensitive field names."""
import json
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step, transform


def main():
    workflow = chain("p195-mask", [
        {"id": "produce", "kind": "set", "fields": {
            "customer": "Alice", "password": "bluebird",
            "nested": {"credentials": {"value": "violet"}},
            "items": [{"api_key": "yellow"}],
        }},
        transform("compose", operation="template", output_field="reply",
                  template="Hello {{$node.produce.customer}}"),
    ])
    with TemporaryDirectory() as tmp:
        with launch(test_binary(), Path(tmp) / "masked.sqlite") as base:
            save(base, workflow)
            run = run_to_end(base, workflow["id"], {})
            assert step(run, "compose")["output"]["reply"] == "Hello Alice", run
            catalog = call(base, f"/api/workflows/{workflow['id']}/nodes/compose/upstream-fields?workspace_id=default")
            upstream = next(node for node in catalog["upstream_nodes"] if node["id"] == "produce")
            fields = {field["token"]: field["preview"] for field in upstream["fields"]}
            for token in ("{{$node.produce}}", "{{$node.produce.password}}",
                          "{{input.password}}", "{{produce.nested.credentials.value}}",
                          "{{$node.produce.items}}"):
                assert fields[token] == "***", token
            assert fields["{{$node.produce.customer}}"] == "Alice"
            response = json.dumps(catalog)
            assert not any(word in response for word in ("bluebird", "violet", "yellow"))
            thread = call(base, "/api/chat/sessions", method="POST", status=201,
                          payload={"mode": "workflow", "workflow_id": workflow["id"]})
            turn = call(base, f"/api/chat/sessions/{thread['id']}/messages", method="POST",
                        payload={"content": "Evaluate"})
            linked = call(base, f"/api/runs/{turn['assistant']['run_id']}")
            assert step(linked, "compose")["output"]["reply"] == "Hello Alice", linked
    print("phase 195 passive catalog name mask graph and chat smoke passed")


if __name__ == "__main__":
    main()
