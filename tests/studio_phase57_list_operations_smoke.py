"""Schema-27 list operations of the transform node, through the real queue and
worker: sort, limit, dedupe, summarize and split out; what an older schema and
a bad binding are refused for; and that schema-26 documents still run."""

import json
import os
import subprocess
import sys
import time
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary

ORDERS = [
    {"id": 1, "customer": "ana", "city": "Recife", "total": 30, "lines": ["pen", "ink"]},
    {"id": 2, "customer": "bo", "city": "Lisboa", "total": 5.5, "lines": ["cup"]},
    {"id": 3, "customer": "ana", "city": "Recife", "total": 120, "lines": []},
    {"id": 4, "customer": "cy", "city": "Recife", "total": None, "lines": ["pad", "pen", "bag"]},
    {"id": 5, "customer": "di", "total": 12, "lines": ["pen"]},
    {"id": 6, "customer": "bo", "city": "Lisboa", "total": 40, "lines": ["mug"]},
]


def call(base, path, *, method="GET", payload=None, status=200, timeout=40):
    body = None if payload is None else json.dumps(payload).encode()
    headers = {"Content-Type": "application/json"} if body is not None else {}
    try:
        response = urlopen(Request(base + path, body, headers, method=method), timeout=timeout)
    except HTTPError as error:
        response = error
    with response:
        data = response.read()
        assert response.status == status, (method, path, response.status, status, data[:600])
        return json.loads(data) if data else None


def transform(node_id, **binding):
    return {"id": node_id, "kind": "transform", "transform": binding}


def chain(workflow_id, nodes, schema=27, mode="full_access"):
    ordered = [{"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}}, *nodes]
    return {
        "schema_version": schema, "id": workflow_id, "name": workflow_id, "permission_mode": mode,
        "nodes": ordered,
        "edges": [{"from": a["id"], "from_port": "main", "to": b["id"], "to_port": "main"}
                  for a, b in zip(ordered, ordered[1:])]}


def save(base, workflow, status=201):
    return call(base, "/api/workflows", method="POST", status=status,
                payload={"workflow": workflow, "expected_revision": None})


def run_to_end(base, workflow_id, payload):
    run_id = call(base, "/api/runs", method="POST", status=202,
                  payload={"workflow_id": workflow_id, "input": payload})["run_id"]
    deadline = time.time() + 40
    while time.time() < deadline:
        run = call(base, f"/api/runs/{run_id}")
        if run["state"] in {"succeeded", "dead_letter", "cancelled"}:
            return run
        time.sleep(0.05)
    raise AssertionError(("run did not end", workflow_id, run))


def output(run, node_id):
    return next(item for item in run["steps"] if item["node_id"] == node_id)["output"]


PIPELINE = [
    transform("ranked", operation="sort", array_path=["orders"], field="total", order="desc"),
    transform("customers", operation="dedupe", array_path=["orders"], keys=["customer"], output_field="one_each"),
    transform("top", operation="limit", array_path=["one_each"], count=2, output_field="top"),
    transform("tail", operation="limit", array_path=["orders"], count=2, output_field="tail", **{"from": "last"}),
    transform("lines", operation="split_out", array_path=["orders"], field="lines", output_field="lines"),
    transform("by_city", operation="summarize", array_path=["orders"], group_by="city", output_field="by_city",
              aggregations=[{"function": "count", "as": "orders"},
                            {"function": "sum", "field": "total", "as": "revenue"},
                            {"function": "avg", "field": "total", "as": "average"},
                            {"function": "max", "field": "total", "as": "largest"},
                            {"function": "count_unique", "field": "customer", "as": "customers"},
                            {"function": "collect", "field": "id", "as": "ids"}]),
    transform("items", operation="summarize", array_path=["lines"], group_by="lines", output_field="items",
              aggregations=[{"function": "count", "as": "sold"}]),
    transform("best", operation="sort", array_path=["items"], field="sold", order="desc", output_field="best"),
    transform("totals", operation="summarize", array_path=["orders"], output_field="totals",
              aggregations=[{"function": "sum", "field": "total", "as": "revenue"},
                            {"function": "min", "field": "total", "as": "smallest"}]),
]


def pipeline(base):
    saved = save(base, chain("p57-orders", PIPELINE))
    assert saved["workflow"]["schema_version"] == 27, saved
    run = run_to_end(base, "p57-orders", {"orders": ORDERS})
    assert run["state"] == "succeeded", run

    ranked = output(run, "ranked")
    # Largest first; the order without a total stays last in either direction.
    assert [row["id"] for row in ranked["orders"]] == [3, 6, 1, 5, 2, 4], ranked
    assert ranked["transform_operation"] == "sort" and ranked["transform_count"] == {"in": 6, "out": 6}, ranked

    customers = output(run, "customers")
    # The first order of each customer, in the ranked order; the list itself is untouched.
    assert [row["id"] for row in customers["one_each"]] == [3, 6, 5, 4], customers
    assert len(customers["orders"]) == 6 and customers["transform_count"] == {"in": 6, "out": 4}, customers

    assert [row["id"] for row in output(run, "top")["top"]] == [3, 6]
    assert [row["id"] for row in output(run, "tail")["tail"]] == [2, 4]

    lines = output(run, "lines")["lines"]
    # One row per line item with the order's other fields; an order without lines gives none.
    assert [(row["id"], row["lines"]) for row in lines] == [
        (6, "mug"), (1, "pen"), (1, "ink"), (5, "pen"), (2, "cup"), (4, "pad"), (4, "pen"), (4, "bag")], lines
    assert all(row["customer"] for row in lines)

    by_city = output(run, "by_city")["by_city"]
    assert by_city == [
        {"city": "Recife", "orders": 3, "revenue": 150, "average": 75, "largest": 120, "customers": 2, "ids": [3, 1, 4]},
        {"city": "Lisboa", "orders": 2, "revenue": 45.5, "average": 22.75, "largest": 40, "customers": 1, "ids": [6, 2]},
        {"city": None, "orders": 1, "revenue": 12, "average": 12, "largest": 12, "customers": 1, "ids": [5]},
    ], by_city

    best = output(run, "best")["best"]
    assert best[0] == {"lines": "pen", "sold": 3}, best
    assert {row["lines"] for row in best} == {"pen", "ink", "cup", "pad", "bag", "mug"}, best

    totals = output(run, "totals")
    assert totals["totals"] == {"revenue": 207.5, "smallest": 5.5}, totals
    assert totals["transform_count"] == {"in": 6, "out": 1}, totals
    # Earlier results travel on: the last step still carries the first one's list.
    assert [row["id"] for row in totals["orders"]] == [3, 6, 1, 5, 2, 4]
    return run


def gating(base):
    # The same operations in an older document are refused, with the schema they need.
    for node in PIPELINE[:5]:
        refused = save(base, chain("p57-old", [node], schema=26), status=400)
        operation = node["transform"]["operation"]
        assert refused["message"] == f"transform operation {operation} requires workflow schema_version 27", refused
    # A schema-26 document with the operations it always had still saves and runs.
    older = chain("p57-compatible", [
        transform("kept", operation="filter_array", array_path=["orders"], field="city", matcher="equals",
                  value="Lisboa", output_field="kept"),
        transform("named", operation="rename", mapping={"kept": "lisbon"}),
    ], schema=26)
    assert save(base, older)["workflow"]["schema_version"] == 26
    run = run_to_end(base, "p57-compatible", {"orders": ORDERS})
    assert run["state"] == "succeeded", run
    assert [row["id"] for row in output(run, "named")["lisbon"]] == [2, 6], output(run, "named")
    # A schema newer than this runtime knows is refused.
    save(base, chain("p57-future", [PIPELINE[0]], schema=28), status=400)

    bad = [
        dict(operation="sort"),
        dict(operation="sort", array_path=["orders"], field="not a field"),
        dict(operation="sort", array_path=["orders"], order="up"),
        dict(operation="limit", array_path=["orders"]),
        dict(operation="limit", array_path=["orders"], count=0),
        dict(operation="limit", array_path=["orders"], count=10_001),
        dict(operation="dedupe", array_path=["orders"], keys=[]),
        dict(operation="summarize", array_path=["orders"]),
        dict(operation="summarize", array_path=["orders"], aggregations=[{"function": "median", "field": "total", "as": "m"}]),
        dict(operation="summarize", array_path=["orders"], aggregations=[{"function": "sum", "as": "s"}]),
        dict(operation="summarize", array_path=["orders"], group_by="city", aggregations=[{"function": "count", "as": "city"}]),
        dict(operation="split_out", array_path=["orders"]),
        dict(operation="sort", array_path=["orders"], direction="up"),
    ]
    for binding in bad:
        body = json.dumps({"workflow": chain("p57-bad", [transform("bad", **binding)]), "expected_revision": None}).encode()
        try:
            urlopen(Request(base + "/api/workflows", body, {"Content-Type": "application/json"}, method="POST"), timeout=20)
        except HTTPError as error:
            assert error.code in (400, 422), (binding, error.code)
        else:
            raise AssertionError(("accepted", binding))
    assert call(base, "/api/workflows/p57-bad", status=404) is not None


def failures(base):
    # A list operation on something that is not a list fails the step: it is not an empty result.
    save(base, chain("p57-notalist", [transform("ranked", operation="sort", array_path=["orders"])]))
    for payload in ({"orders": {"id": 1}}, {"other": []}, {"orders": "many"}):
        run = run_to_end(base, "p57-notalist", payload)
        assert run["state"] == "dead_letter", (payload, run["state"])
        step = next(item for item in run["steps"] if item["node_id"] == "ranked")
        assert step["state"] != "succeeded" and not step.get("output"), step
    # An empty list is a list.
    run = run_to_end(base, "p57-notalist", {"orders": []})
    assert run["state"] == "succeeded" and output(run, "ranked")["orders"] == [], run

    # In plan mode the step says it was planned; a transform has no outside effect to hold back.
    planned_node = {**transform("top", operation="limit", array_path=["orders"], count=1), "permission_mode": "plan"}
    save(base, chain("p57-plan", [planned_node]))
    preview = call(base, "/api/workflows/p57-plan/plan", method="POST", payload={})
    assert preview["dry_run"] is True, preview
    run = run_to_end(base, "p57-plan", {"orders": ORDERS})
    assert run["state"] == "succeeded", run
    planned = output(run, "top")
    assert planned.get("planned") is True and [row["id"] for row in planned["orders"]] == [1], planned


def surfaces(base, binary, database, tmp):
    health = call(base, "/api/system/health")
    assert health["schema_version"] == 27 and health["node_kind_count"] == 28, health
    check = call(base, "/api/system/self-check", method="POST", payload={})
    assert check["ok"] is True, check

    # The stored document comes back as it was written, new options included.
    stored = call(base, "/api/workflows/p57-orders")
    node = next(item for item in stored["workflow"]["nodes"] if item["id"] == "tail")
    assert node["transform"] == {"operation": "limit", "array_path": ["orders"], "count": 2, "from": "last",
                                 "output_field": "tail"}, node

    # A workflow test can assert on a list operation's result.
    call(base, "/api/workflows/p57-orders/tests", method="POST", status=201, payload={
        "id": "p57-revenue", "name": "Revenue", "input_payload": {"orders": ORDERS},
        "assertions": [{"type": "status_ok"},
                       {"type": "equals_path", "target": "output.totals.totals.revenue", "value": 207.5},
                       {"type": "equals_path", "target": "output.totals.best.0.lines", "value": "pen"}]})
    report = call(base, "/api/workflows/p57-orders/tests/run", method="POST", payload={})
    assert report["failed"] == 0 and report["passed"] == 1, report
    # That was this workflow's second run. Results named after their own node (`top`, `lines`,
    # `by_city`...) are still there: before this phase the expression scope dropped them from
    # the second run on, because every node then has an earlier output under its id.
    again = call(base, f"/api/runs/{report['results'][0]['run_id']}")
    assert [row["id"] for row in output(again, "top")["top"]] == [3, 6], output(again, "top")
    assert output(again, "by_city")["by_city"][0]["revenue"] == 150, output(again, "by_city")
    assert "$node" not in json.dumps(again["steps"]), "the scope itself never reaches a step's output"

    # The headless CLI runs a schema-27 file through the same queue.
    document = tmp / "cli.json"
    document.write_text(json.dumps(chain("p57-cli", [PIPELINE[0], PIPELINE[8]])))
    done = subprocess.run(
        [str(binary), "run", "--workflow", str(document), "--input", json.dumps({"orders": ORDERS})],
        capture_output=True, text=True, timeout=60, env={**os.environ, "REDDINGTON_DB": str(database)})
    assert done.returncode == 0, (done.returncode, done.stdout[-400:], done.stderr[-400:])
    result = json.loads(done.stdout)
    assert result["state"] == "succeeded", result
    assert '"revenue": 207.5' in json.dumps(result), done.stdout[-600:]


def main():
    binary = test_binary()
    with TemporaryDirectory() as tmp:
        tmp = Path(tmp)
        database = tmp / "phase57.sqlite"
        with launch(binary, database) as base:
            pipeline(base)
            gating(base)
            failures(base)
            surfaces(base, binary, database, tmp)
    print(json.dumps({"studio_phase57_list_operations": "passed"}))


if __name__ == "__main__":
    sys.exit(main())
