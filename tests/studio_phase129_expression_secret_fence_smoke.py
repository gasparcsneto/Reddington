"""Prevent masking-bypass through expression arguments or intermediate values."""
import json
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step, transform

KEY = "sk-" + "f6G2" * 6
PIPELINE = "input.message | replace: 'prefix', 'sk-' | replace: '-', '-example' | slice: 3"


def preview(base, token, payload):
    return call(base, "/api/expressions/preview", method="POST",
                payload={"template": "{{" + token + "}}", "context": {"input": payload}})


def main():
    with TemporaryDirectory() as folder, launch(test_binary(), Path(folder) / "p129.sqlite") as base:
        direct = preview(base, f"input.absent | default: '{KEY}' | slice: 3", {})
        assert direct["rendered"] == "***" and direct["unresolved_tokens"] == ["***"], direct
        assert KEY[3:] not in json.dumps(direct), "literal credential suffix reached preview"
        formed = preview(base, PIPELINE, {"message": "prefix"})
        assert formed["unresolved_tokens"] == [PIPELINE], formed
        assert formed["rendered"] == "{{" + PIPELINE + "}}", formed
        object_key = preview(base, "input.record | keys | first | slice: 3",
                             {"record": {KEY: "value"}})
        assert object_key["unresolved_tokens"] == ["input.record | keys | first | slice: 3"], object_key
        assert KEY[3:] not in json.dumps(object_key), "credential-shaped object key reached preview"

        clean = preview(base, "input.message | replace: 'prefix', 'accepted' | upper", {"message": "prefix"})
        assert clean["rendered"] == "ACCEPTED" and not clean["unresolved_tokens"], clean
        template = "{{" + PIPELINE + "}}"
        graph = chain("p129-fence", [
            {"id": "data", "kind": "set", "fields": {"message": "prefix"}},
            transform("answer", operation="template", output_field="reply", template=template),
        ])
        save(base, graph)
        run = run_to_end(base, "p129-fence", {})
        assert run["state"] == "succeeded" and step(run, "answer")["output"]["reply"] == template, run

        session = call(base, "/api/chat/sessions", method="POST", status=201,
                       payload={"mode": "workflow", "workflow_id": "p129-fence", "title": "Expression fence"})
        turn = call(base, f"/api/chat/sessions/{session['id']}/messages", method="POST",
                    payload={"content": "Evaluate"})
        executed = call(base, f"/api/runs/{turn['assistant']['run_id']}")
        assert step(executed, "answer")["output"]["reply"] == template, executed
    print(json.dumps({"studio_phase129_expression_secret_fence": "passed"}))


if __name__ == "__main__":
    main()
