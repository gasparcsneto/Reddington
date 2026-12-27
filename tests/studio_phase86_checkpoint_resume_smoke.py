"""Resume a real, explicitly stopped workflow checkpoint without replaying side effects."""
from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.request import Request, urlopen

from server_harness import launch, max_schema, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, save, step, wait_run
from studio_phase82_run_up_to_node_smoke import alert, start, titles
from studio_phase8_api_smoke import wait_gate
from studio_phase66_honest_steps_smoke import agent, provider
from stand_in_model import serving, REPLY


def flow(identity, later_title="After checkpoint", manual=True, **extra):
    later = alert("later", later_title)
    if manual:
        later["permission_mode"] = "manual"
    return {
        **chain(identity, [
            alert("prior", "Before checkpoint"),
            {"id": "save", "kind": "checkpoint", "checkpoint": {"label": "Saved", "action": "save"}},
            later,
        ], schema=max_schema()),
        **extra,
    }


def stopped(base, identity):
    run = wait_run(base, start(base, identity, {"order": 7}, "save")["run_id"])
    assert run["state"] == "succeeded", run
    return run, step(run, "save")["output"]["checkpoint_id"]


def resume(base, checkpoint, status=202, scope=""):
    return call(base, f"/api/checkpoints/{checkpoint}/resume{scope}",
                method="POST", payload={}, status=status)


def main():
    with TemporaryDirectory() as folder, launch(test_binary(), Path(folder) / "phase86.sqlite") as base:
        save(base, flow("p86-workflow"))
        source, checkpoint = stopped(base, "p86-workflow")
        assert titles(base) == ["Before checkpoint"]
        stored = call(base, f"/api/checkpoints/{checkpoint}")
        assert stored["workflow_revision"] == source["revision"]
        # Teleport no longer silently restarts the workflow or creates a child.
        before = len(call(base, "/api/checkpoints"))
        rejected = call(base, f"/api/checkpoints/{checkpoint}/teleport", method="POST",
                        payload={"provider_id": "llama-local", "resume": True}, status=409)
        assert "handoff" in rejected["message"]
        assert len(call(base, "/api/checkpoints")) == before
        assert titles(base) == ["Before checkpoint"]

        # A user-created row cannot impersonate the actual checkpoint of a run.
        forged = call(base, "/api/checkpoints", method="POST", status=201, payload={
            "label": "Manual", "workflow_id": "p86-workflow", "run_id": source["id"],
            "workflow_revision": source["revision"], "active_node_id": "save",
            "paused_node_id": "save",
        })
        resume(base, forged["id"], status=409)

        call(base, "/api/workspaces", method="POST", status=201,
             payload={"id": "p86-other", "name": "Other"})
        resume(base, checkpoint, status=403, scope="?workspace_id=p86-other")

        # A new revision does not change the continuation of a pinned run.
        call(base, "/api/workflows", method="POST", status=201,
             payload={"workflow": flow("p86-workflow", "Wrong revision"), "expected_revision": 1})
        # Competing admissions from independent HTTP calls cannot duplicate the run.
        def compete():
            request = Request(f"{base}/api/checkpoints/{checkpoint}/resume", b"{}",
                              {"Content-Type": "application/json"}, method="POST")
            with urlopen(request, timeout=30) as response:
                return response.status, json.load(response)

        with ThreadPoolExecutor(max_workers=2) as pool:
            admissions = sorted(pool.map(lambda _: compete(), range(2)), key=lambda pair: pair[0])
        assert [status for status, _ in admissions] == [200, 202], admissions
        admitted = admissions[1][1]
        resumed = admitted["run_id"]
        assert admissions[0][1]["run_id"] == resumed and admissions[0][1]["reused"], admissions
        assert admitted["revision"] == source["revision"] and not admitted["reused"]
        wait_gate(base, resumed, "later")
        view = call(base, f"/api/runs/{resumed}")
        assert view["resume_after"] == "save" and view["replay_of"] == source["id"], view
        for identity in ("start", "prior", "save"):
            item = step(view, identity)
            assert item["restored"] and item["not_run"] and item["attempt"] == 0, item
            assert item["output"] == step(source, identity)["output"], item
        assert titles(base) == ["Before checkpoint"], titles(base)
        again = resume(base, checkpoint, status=200)
        assert again["run_id"] == resumed and again["reused"]
        events = call(base, f"/api/runs/{resumed}/events")
        assert any(event["kind"] == "run.resumed_after" for event in events)
        assert not any(event["kind"] == "step.claimed" and event["node_id"] in ("start", "prior", "save") for event in events)
        call(base, f"/api/approvals/{resumed}/later/approve", method="POST", payload={"note": "continue"})
        finished = wait_run(base, resumed)
        assert finished["state"] == "succeeded", finished
        assert titles(base) == ["After checkpoint", "Before checkpoint"], titles(base)
        timeline = call(base, f"/api/runs/{resumed}/timeline")
        assert all(item["restored"] and item["not_run"] and item["status"] == "skipped"
                   for item in timeline["steps"] if item["node_id"] in ("start", "prior", "save")), timeline
        call(base, f"/api/runs/{resumed}/replay", method="POST", status=409, payload={})
        resume(base, checkpoint, status=200)
        assert titles(base) == ["After checkpoint", "Before checkpoint"]

        # A complete run is not a paused frontier.
        save(base, flow("p86-complete", manual=False))
        completed = wait_run(base, start(base, "p86-complete", {"order": 9})["run_id"])
        complete_id = step(completed, "save")["output"]["checkpoint_id"]
        resume(base, complete_id, status=409)

        # Cumulative budget accounting is not implemented; don't reset a ceiling.
        save(base, flow("p86-budget", manual=False, limits={"max_steps": 100}))
        _, limited = stopped(base, "p86-budget")
        refused = resume(base, limited, status=409)
        assert "budget" in refused["message"], refused

        # A restored agent reply is data, not a newly claimed model call or trace.
        with serving() as model:
            provider(base, "p86-model", model)
            graph = flow("p86-agent", manual=False)
            graph["nodes"][1] = agent("prior", "p86-model")
            save(base, graph)
            original, checkpoint = stopped(base, "p86-agent")
            assert step(original, "prior")["output"]["reply"] == REPLY
            assert call(base, f"/api/runs/{original['id']}/limits")["spent"]["model_calls"] == 1
            assert call(base, f"/api/runs/{original['id']}/delegation-traces")
            continued = wait_run(base, resume(base, checkpoint)["run_id"])
            assert continued["state"] == "succeeded", continued
            assert step(continued, "prior")["output"]["reply"] == REPLY
            assert call(base, f"/api/runs/{continued['id']}/limits")["spent"]["model_calls"] == 0
            assert not call(base, f"/api/runs/{continued['id']}/delegation-traces")

    print("phase 86 checkpoint resume smoke passed")


if __name__ == "__main__":
    main()
