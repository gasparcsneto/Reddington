"""An n8n Merge node converted into a join: the branches of an If meet again
and the workflow runs on, an input left unconnected, and a loop back."""

from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, run_to_end, save, step

PAID = {"conditions": {"conditions": [{"leftValue": "={{ $json.paid }}", "rightValue": "",
        "operator": {"type": "boolean", "operation": "true", "singleValue": True}}]}}


def node(kind, name, parameters=None):
    return {"name": name, "type": f"n8n-nodes-base.{kind}", "parameters": parameters or {}}


def wires(**connections):
    """name -> one list per output of (target, input number)."""
    return {name.replace("_", " "): {"main": [[{"node": to, "type": "main", "index": index} for to, index in output]
                                              for output in outputs]}
            for name, outputs in connections.items()}


def convert(base, nodes, connections):
    done = call(base, "/api/integrations/n8n/convert", method="POST",
                payload={"workflow": {"name": "Merged", "nodes": nodes, "connections": connections}})
    assert done["report"]["valid"] is True, done["report"]
    return done


def by_id(workflow, node_id):
    return next(item for item in workflow["nodes"] if item["id"] == node_id)


def edge(workflow, source, target):
    return next((item for item in workflow["edges"] if item["from"] == source and item["to"] == target), None)


def check_branches_meet(base):
    nodes = [node("manualTrigger", "Go"), node("if", "Check", PAID), node("set", "Yes"), node("set", "No"),
             node("merge", "Merge"), node("set", "After")]
    done = convert(base, nodes, wires(Go=[[("Check", 0)]], Check=[[("Yes", 0)], [("No", 0)]],
                                      Yes=[[("Merge", 0)]], No=[[("Merge", 1)]], Merge=[[("After", 0)]]))
    workflow, report = done["workflow"], done["report"]
    assert by_id(workflow, "merge") == {"id": "merge", "kind": "join", "inputs": ["input1", "input2"]}, workflow["nodes"]
    assert edge(workflow, "yes", "merge")["to_port"] == "input1" and edge(workflow, "no", "merge")["to_port"] == "input2"
    assert report["placeholders"] == 0, report
    noted = str(report["pending"])
    assert "under `inputs`" in noted and "dropped" not in noted, noted

    save(base, {**workflow, "id": "p81-branches", "permission_mode": "full_access"})
    for paid, ran, skipped in ((True, "yes", "no"), (False, "no", "yes")):
        run = run_to_end(base, "p81-branches", {"paid": paid, "order": 7})
        assert run["state"] == "succeeded", run
        assert step(run, ran)["state"] == "succeeded" and step(run, skipped)["state"] == "skipped", run["steps"]
        # The join waits for both branches, runs on the one that produced, and the flow goes on.
        inputs = step(run, "merge")["output"]["inputs"]
        states = {item["port"]: item["state"] for item in inputs}
        assert states == {"input1": "produced" if paid else "skipped", "input2": "skipped" if paid else "produced"}, inputs
        produced = next(item for item in inputs if item["state"] == "produced")
        assert produced["value"]["order"] == 7, produced
        assert step(run, "after")["state"] == "succeeded", run["steps"]


def check_both_inputs_run(base):
    nodes = [node("manualTrigger", "Go"), node("set", "Left"), node("set", "Right"), node("merge", "Merge"),
             node("set", "After")]
    done = convert(base, nodes, wires(Go=[[("Left", 0), ("Right", 0)]], Left=[[("Merge", 0)]],
                                      Right=[[("Merge", 1)]], Merge=[[("After", 0)]]))
    save(base, {**done["workflow"], "id": "p81-both", "permission_mode": "full_access"})
    run = run_to_end(base, "p81-both", {"order": 9})
    assert run["state"] == "succeeded", run
    inputs = step(run, "merge")["output"]["inputs"]
    assert [(item["port"], item["state"]) for item in inputs] == [("input1", "produced"), ("input2", "produced")], inputs
    assert step(run, "after")["state"] == "succeeded"


def check_what_cannot_be_a_join(base):
    nodes = [node("manualTrigger", "Go"), node("set", "First"), node("merge", "Merge"), node("set", "After"),
             node("merge", "Alone"), node("compareDatasets", "Compare")]
    # One input connected, and a second connection that comes back from after the merge.
    done = convert(base, nodes, wires(Go=[[("First", 0)]], First=[[("Merge", 0)]], Merge=[[("After", 0)]],
                                      After=[[("Merge", 1)]]))
    workflow, report = done["workflow"], done["report"]
    assert by_id(workflow, "merge") == {"id": "merge", "kind": "set", "fields": {"converted_from": "merge"}}
    assert edge(workflow, "first", "merge")["to_port"] == "main" and edge(workflow, "after", "merge") is None
    assert by_id(workflow, "alone")["kind"] == "set" and by_id(workflow, "compare")["kind"] == "set"
    assert report["placeholders"] == 3, report
    noted = str(report["pending"])
    assert "a workflow here has no loops" in noted and "fewer than two inputs of this merge" in noted, noted
    assert "compare_lists" in noted, noted
    save(base, {**workflow, "id": "p81-single", "permission_mode": "full_access"})
    run = run_to_end(base, "p81-single", {"order": 3})
    assert run["state"] == "succeeded" and step(run, "after")["state"] == "succeeded", run


def main():
    binary = test_binary()
    with TemporaryDirectory() as tmp:
        with launch(binary, Path(tmp) / "phase81.sqlite") as base:
            check_branches_meet(base)
            check_both_inputs_run(base)
            check_what_cannot_be_a_join(base)
    print("phase 81 merge join smoke passed")


if __name__ == "__main__":
    main()
