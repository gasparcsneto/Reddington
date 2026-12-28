"""Knowledge ingest only renders explicitly configured templates."""
import json
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step


def verify(base, run, text):
    assert run["state"] == "succeeded", run
    plan = step(run, "preview")["output"]
    assert plan["planned"] and not plan["written"], plan
    assert plan["preview"]["preview"] == text, plan
    for node_id, expected in (("literal", text), ("configured", "configured hidden-marker / " + text)):
        result = step(run, node_id)["output"]
        assert result["written"], result
        document = call(base, f"/api/knowledge/documents/{result['document_id']}")
        assert document["content"] == expected, document
        assert result["preview"]["preview"] == expected, result


def main():
    with TemporaryDirectory() as folder, launch(test_binary(), Path(folder) / "phase159.sqlite") as base:
        graph = chain("p159-knowledge", [
            {"id": "marker", "kind": "set", "fields": {"private_marker": "hidden-marker"}},
            {"id": "content", "kind": "transform", "transform": {
                "operation": "template", "template": "{{input.prompt}}", "output_field": "content",
            }},
            {"id": "preview", "kind": "knowledge", "permission_mode": "plan", "knowledge": {
                "operation": "ingest", "title": "Preview only",
            }},
            {"id": "literal", "kind": "knowledge", "knowledge": {
                "operation": "ingest", "title": "Literal document",
            }},
            {"id": "configured", "kind": "knowledge", "knowledge": {
                "operation": "ingest", "title": "Configured document",
                "content_template": "configured {{input.private_marker}} / {{input.content}}",
            }},
        ], schema=32)
        save(base, graph)
        for tag in ("first", "second"):
            text = tag + " literal {{input.private_marker}}"
            verify(base, run_to_end(base, "p159-knowledge", {"prompt": text}), text)
        text = "third literal {{input.private_marker}}"
        thread = call(base, "/api/chat/sessions", method="POST", status=201,
                      payload={"mode": "workflow", "workflow_id": "p159-knowledge"})
        turn = call(base, f"/api/chat/sessions/{thread['id']}/messages", method="POST",
                    payload={"content": text})
        verify(base, call(base, f"/api/runs/{turn['assistant']['run_id']}"), text)
        documents = call(base, "/api/knowledge/documents")
        assert len(documents) == 6, documents
        assert not any(doc["title"] == "Preview only" for doc in documents)
    print(json.dumps({"studio_phase159_knowledge_literal_content": "passed"}))


if __name__ == "__main__":
    main()
