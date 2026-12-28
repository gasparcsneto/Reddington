"""The expression picker cannot combine one workflow with another workspace."""
import json
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, step, transform


def main():
    with TemporaryDirectory() as folder:
        path = Path(folder) / "phase162.sqlite"
        with launch(test_binary(), path) as base:
            call(base, "/api/workspaces", method="POST", status=201,
                 payload={"id": "other-space", "name": "Other space"})
            for workspace, region in [("default", "local"), ("other-space", "foreign")]:
                call(base, "/api/variables", method="POST", status=201, payload={
                    "id": "region-" + workspace, "workspace_id": workspace,
                    "key": "REGION", "value": region,
                })
            workflow = chain("p162-scope", [
                {"id": "source", "kind": "set", "fields": {"marker": "from-scope"}},
                transform("answer", operation="template", output_field="region",
                          template="{{vars.REGION}}"),
            ])
            call(base, "/api/workflows?workspace_id=other-space", method="POST", status=201,
                 payload={"workflow": workflow, "expected_revision": None})
            run = run_to_end(base, "p162-scope", {})
            assert run["state"] == "succeeded" and step(run, "answer")["output"]["region"] == "foreign"
            endpoint = "/api/expressions/preview"
            body = {"template": "{{vars.REGION}} / {{$node.source.marker}}",
                    "workflow_id": "p162-scope"}
            upstream = "/api/workflows/p162-scope/nodes/answer/upstream-fields"
            for scope in ({}, {"workspace_id": "other-space"}):
                preview = call(base, endpoint, method="POST", payload={**body, **scope})
                assert preview["rendered"] == "foreign / from-scope", preview
                fields = call(base, upstream + ("?workspace_id=other-space" if scope else ""))
                assert fields["workspace_id"] == "other-space", fields
                assert any(v["key"] == "REGION" and v["preview"] == "foreign"
                           for v in fields["workspace_variables"]), fields
            call(base, endpoint, method="POST", status=400,
                 payload={**body, "workspace_id": "default"})
            call(base, upstream + "?workspace_id=default", status=400)
            new = call(base, endpoint, method="POST", payload={
                "workflow_id": "not-saved", "workspace_id": "default",
                "template": "{{vars.REGION}} / {{input.sample}}",
                "context": {"input": {"sample": "typed"}},
            })
            assert new["rendered"] == "local / typed", new
            thread = call(base, "/api/chat/sessions", method="POST", status=201, payload={
                "mode": "workflow", "workflow_id": "p162-scope",
                "workspace_id": "other-space", "title": "Other workspace",
            })
            turn = call(base, f"/api/chat/sessions/{thread['id']}/messages", method="POST",
                        payload={"content": "Run normally"})
            view = call(base, f"/api/runs/{turn['assistant']['run_id']}")
            assert view["state"] == "succeeded" and step(view, "answer")["output"]["region"] == "foreign"
    print(json.dumps({"studio_phase162_expression_workspace": "passed"}))


if __name__ == "__main__":
    main()
