"""Synthetic workflows for the editor and queue experiments."""
from uuid import NAMESPACE_URL, uuid5


def node(name, kind, version, x, y, parameters=None, **options):
    return {
        "id": str(uuid5(NAMESPACE_URL, f"https://example.invalid/reddington/c2/{name}")),
        "name": name, "type": f"n8n-nodes-base.{kind}", "typeVersion": version,
        "position": [x, y], "parameters": parameters or {}, **options,
    }


def workflow(name, nodes, wires):
    connections = {
        source: {"main": [[{"node": target, "type": "main", "index": 0} for target in targets]
                          for targets in outputs]}
        for source, outputs in wires.items()
    }
    return {"name": name, "nodes": nodes, "connections": connections,
            "settings": {"executionOrder": "v1", "saveManualExecutions": True}}


def set_json(name, x, y, data):
    return node(name, "set", 3.4, x, y, {"mode": "raw", "jsonOutput": data, "options": {}})


def scale(count):
    nodes = [node("Start", "manualTrigger", 1, 0, 0)]
    for i in range(1, count):
        row, col = divmod(i, 10)
        nodes.append(set_json(f"Step {i:03}", col * 190, row * 135, f'{{"stage":{i}}}'))
    return workflow(f"C2 Scale {count}", nodes, {
        a["name"]: [[b["name"]]] for a, b in zip(nodes, nodes[1:])
    })


def branch_loop():
    nodes = [
        node("Start", "manualTrigger", 1, 0, 0),
        set_json("Seed", 175, 0, '{"items":[1,2,3]}'),
        node("Split items", "splitOut", 1, 350, 0, {"fieldToSplitOut": "items", "options": {}}),
        node("Batches", "splitInBatches", 3, 525, 0, {"batchSize": 1, "options": {}}),
        node("Check threshold", "if", 2.2, 715, 155, {
            "conditions": {
                "options": {"caseSensitive": True, "typeValidation": "strict", "version": 2},
                "combinator": "and",
                "conditions": [{"id": "reddington-threshold", "leftValue": "={{ $json.items }}",
                                "rightValue": 2, "operator": {"type": "number", "operation": "gte"}}],
            }
        }),
        set_json("Above", 900, 85, '{"path":"above"}'),
        set_json("Below", 900, 240, '{"path":"below"}'),
        set_json("Done", 715, -95, '{"done":true}'),
    ]
    return workflow("C2 Branch and Loop", nodes, {
        "Start": [["Seed"]], "Seed": [["Split items"]], "Split items": [["Batches"]],
        "Batches": [["Done"], ["Check threshold"]], "Check threshold": [["Above"], ["Below"]],
        "Above": [["Batches"]], "Below": [["Batches"]],
    })


def error_workflow():
    return workflow("C2 Visual Errors", [
        node("Start", "manualTrigger", 1, 0, 0),
        node("Intentional error", "stopAndError", 1, 220, 0,
             {"errorMessage": "C2 synthetic failure"}),
    ], {"Start": [["Intentional error"]]})


def subworkflow():
    return workflow("C2 Child", [
        node("Child trigger", "executeWorkflowTrigger", 1.1, 0, 0,
             {"inputSource": "passthrough"}),
        set_json("Child result", 200, 0, '{"child":314}'),
    ], {"Child trigger": [["Child result"]]})


def parent_workflow(child_id):
    return workflow("C2 Parent", [
        node("Start", "manualTrigger", 1, 0, 0),
        node("Call Child", "executeWorkflow", 1.3, 200, 0, {
            "workflowId": {"__rl": True, "value": child_id, "mode": "list"},
            "options": {"waitForSubWorkflow": True},
        }),
    ], {"Start": [["Call Child"]]})


def queue_workflow():
    return workflow("C2 Queue", [
        node("Queue webhook", "webhook", 2.1, 0, 0, {
            "httpMethod": "POST", "path": "reddington-c2-queue", "responseMode": "lastNode",
            "options": {},
        }, webhookId="a50874ff-7608-4bf5-9a0f-ff630e6c77b2"),
        node("Fixture effect", "httpRequest", 4.2, 200, 0, {
            "url": "={{ 'http://reddington-c2-sink:8787/effect?key=' + $json.body.key + '&hold=' + ($json.body.hold || 0) + '&retry=' + ($json.body.retry || 0) }}",
            "options": {"timeout": 20000},
        }, retryOnFail=True, maxTries=2, waitBetweenTries=300),
    ], {"Queue webhook": [["Fixture effect"]]})
