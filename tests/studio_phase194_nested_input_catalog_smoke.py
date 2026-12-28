"""Bounded explicit nested references from the real upstream catalog."""
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step, transform


def main():
    workflow = chain("p194-nested", [
        {"id": "produce", "kind": "set", "fields": {
            "customer": {"name": "Alice", "bad.key": "not addressable"},
            "items": [{"sku": "A"} for _ in range(20)],
            "literal.dot": "not addressable",
        }},
        transform("compose", operation="template", output_field="reply",
                  template="Hello {{$node.produce.customer.name}} / {{$node.produce.items.0.sku}}"),
    ])
    with TemporaryDirectory() as tmp:
        with launch(test_binary(), Path(tmp) / "nested.sqlite") as base:
            save(base, workflow)
            run = run_to_end(base, workflow["id"], {"produce": {"customer": {"name": "Wrong"}}})
            assert step(run, "compose")["output"]["reply"] == "Hello Alice / A", run
            catalog = call(base, f"/api/workflows/{workflow['id']}/nodes/compose/upstream-fields?workspace_id=default")
            upstream = next(node for node in catalog["upstream_nodes"] if node["id"] == "produce")
            fields = {field["token"]: field for field in upstream["fields"]}
            for token in ("{{$node.produce.customer.name}}", "{{$node.produce.items.0.sku}}",
                          "{{$node.produce.items.15.sku}}"):
                assert token in fields and fields[token]["preview"] == "", fields
            for token in ("{{$node.produce.customer.bad.key}}", "{{$node.produce.items.16.sku}}",
                          "{{$node.produce.literal.dot}}"):
                assert token not in fields, fields
            thread = call(base, "/api/chat/sessions", method="POST", status=201,
                          payload={"mode": "workflow", "workflow_id": workflow["id"]})
            turn = call(base, f"/api/chat/sessions/{thread['id']}/messages", method="POST",
                        payload={"content": "Evaluate"})
            linked = call(base, f"/api/runs/{turn['assistant']['run_id']}")
            assert step(linked, "compose")["output"]["reply"] == "Hello Alice / A", linked
    print("phase 194 nested input catalog and linked chat smoke passed")


if __name__ == "__main__":
    main()
