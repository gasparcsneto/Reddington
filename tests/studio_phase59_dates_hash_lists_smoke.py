"""Schema-28 operations of the transform node through the real queue and
worker: dates (now, format, add, difference, parts, rounding), hashes and
keyed hashes, encodings, random ids, and joining or comparing two lists.
Expected values are computed here with Python's standard library."""

import base64
import datetime as dt
import hashlib
import hmac
import json
import os
import subprocess
import sys
import time
import uuid
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, max_schema, test_binary

# The NAME is what a workflow holds. The value lives in the server's environment only.
KEY_NAME = "PHASE59_SIGNING_KEY"
KEY_VALUE = "phase59-" + "k9Z" * 9
BRT = dt.timezone(dt.timedelta(hours=-3))
PLACED = dt.datetime(2026, 1, 31, 10, 15, 30, tzinfo=BRT)
ORDER = {"id": "A-17", "placed": PLACED.isoformat(), "paid": int((PLACED + dt.timedelta(days=1)).timestamp()),
         "note": "ação: 1+1=2 / ok?"}
ORDERS = [{"id": 1, "customer": "ana", "total": 30}, {"id": 2, "customer": "bo", "total": 5},
          {"id": 3, "customer": "cy", "total": 9}]
CUSTOMERS = [{"customer": "ana", "city": "Recife"}, {"customer": "bo", "city": "Lisboa"},
             {"customer": "di", "city": "Faro"}]
YESTERDAY = [{"sku": "a", "price": 1}, {"sku": "b", "price": 2}, {"sku": "c", "price": 3}]
TODAY = [{"sku": "b", "price": 2}, {"sku": "c", "price": 4}, {"sku": "d", "price": 5}]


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


def chain(workflow_id, nodes, schema=28):
    ordered = [{"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}}, *nodes]
    return {
        "schema_version": schema, "id": workflow_id, "name": workflow_id, "permission_mode": "full_access",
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
    return next(item for item in run["steps"] if item["node_id"] == node_id).get("output")


PLACED_PATH = ["order", "placed"]
PIPELINE = [
    transform("stamp", operation="date_now", output_field="started", utc_offset="-03:00"),
    transform("shown", operation="date_format", value_path=PLACED_PATH, format="dd/MM/yyyy 'às' HH:mm", output_field="shown"),
    transform("tokyo", operation="date_format", value_path=PLACED_PATH, utc_offset="+09:00", output_field="tokyo"),
    transform("due", operation="date_add", value_path=PLACED_PATH, amount=1, unit="month", output_field="due"),
    transform("reminder", operation="date_add", value_path=["due"], amount=-36, unit="hour", format="yyyy-MM-dd", output_field="reminder"),
    transform("waited", operation="date_diff", value_path=PLACED_PATH, other_path=["order", "paid"], unit="hour", output_field="waited"),
    transform("weekday", operation="date_extract", value_path=PLACED_PATH, part="weekday", output_field="weekday"),
    transform("week", operation="date_extract", value_path=PLACED_PATH, part="week", output_field="week"),
    transform("month_start", operation="date_round", value_path=PLACED_PATH, unit="month", output_field="month_start"),
    transform("digest", operation="hash", value_path=["order", "note"], output_field="digest"),
    transform("fingerprint", operation="hash", value_path=["order"], algorithm="sha512", encoding="base64", output_field="fingerprint"),
    transform("signature", operation="hash", value_path=["order", "id"], key_env=KEY_NAME, output_field="signature"),
    transform("packed", operation="encode", value_path=["order", "note"], codec="base64url_encode", output_field="packed"),
    transform("unpacked", operation="encode", value_path=["packed"], codec="base64url_decode", output_field="unpacked"),
    transform("query", operation="encode", value_path=["order", "note"], codec="url_encode", output_field="query"),
    transform("request_id", operation="uuid", output_field="request_id"),
    transform("joined", operation="merge_lists", array_path=["orders"], other_path=["customers"], mode="enrich",
              keys=["customer"], output_field="joined"),
    transform("unknown", operation="merge_lists", array_path=["orders"], other_path=["customers"],
              mode="keep_non_matches", keys=["customer"], output_field="unknown"),
    transform("changes", operation="compare_lists", array_path=["yesterday"], other_path=["today"], keys=["sku"],
              output_field="changes"),
]


def pipeline(base):
    saved = save(base, chain("p59-order", PIPELINE))
    assert saved["workflow"]["schema_version"] == 28, saved
    payload = {"order": ORDER, "orders": ORDERS, "customers": CUSTOMERS, "yesterday": YESTERDAY, "today": TODAY}
    before = dt.datetime.now(dt.timezone.utc).replace(microsecond=0)
    run = run_to_end(base, "p59-order", payload)
    after = dt.datetime.now(dt.timezone.utc) + dt.timedelta(seconds=1)
    assert run["state"] == "succeeded", run
    final = output(run, "changes")

    # The clock: within the run, written in the offset that was asked for.
    started = dt.datetime.fromisoformat(final["started"])
    assert before <= started <= after and started.utcoffset() == dt.timedelta(hours=-3), final["started"]

    assert final["shown"] == PLACED.strftime("%d/%m/%Y às %H:%M") == "31/01/2026 às 10:15", final["shown"]
    tokyo = PLACED.astimezone(dt.timezone(dt.timedelta(hours=9)))
    assert final["tokyo"] == tokyo.isoformat() == "2026-01-31T22:15:30+09:00", final["tokyo"]
    # A month after 31 January is the last day of February, at the same time of day.
    assert final["due"] == "2026-02-28T10:15:30-03:00", final["due"]
    due = dt.datetime.fromisoformat(final["due"])
    assert final["reminder"] == (due - dt.timedelta(hours=36)).strftime("%Y-%m-%d") == "2026-02-26", final["reminder"]
    assert final["waited"] == 24, final["waited"]
    assert final["weekday"] == PLACED.isoweekday() == 6 and final["week"] == PLACED.isocalendar()[1] == 5, final
    assert final["month_start"] == "2026-01-01T00:00:00-03:00", final["month_start"]

    note = ORDER["note"].encode()
    assert final["digest"] == hashlib.sha256(note).hexdigest(), final["digest"]
    # Something that is not text is hashed as its compact JSON with keys in order.
    compact = json.dumps(ORDER, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode()
    assert final["fingerprint"] == base64.b64encode(hashlib.sha512(compact).digest()).decode(), final["fingerprint"]
    expected = hmac.new(KEY_VALUE.encode(), ORDER["id"].encode(), hashlib.sha256).hexdigest()
    assert final["signature"] == expected, final["signature"]
    assert final["packed"] == base64.urlsafe_b64encode(note).decode().rstrip("="), final["packed"]
    assert final["unpacked"] == ORDER["note"], final["unpacked"]
    assert final["query"] == "a%C3%A7%C3%A3o%3A%201%2B1%3D2%20%2F%20ok%3F", final["query"]
    assert uuid.UUID(final["request_id"]).version == 4, final["request_id"]

    assert final["joined"] == [
        {"id": 1, "customer": "ana", "total": 30, "city": "Recife"},
        {"id": 2, "customer": "bo", "total": 5, "city": "Lisboa"},
        {"id": 3, "customer": "cy", "total": 9}], final["joined"]
    assert final["unknown"] == [{"id": 3, "customer": "cy", "total": 9}], final["unknown"]
    assert final["changes"] == {
        "only_in_first": [{"sku": "a", "price": 1}],
        "only_in_second": [{"sku": "d", "price": 5}],
        "same": [{"sku": "b", "price": 2}],
        "different": [{"first": {"sku": "c", "price": 3}, "second": {"sku": "c", "price": 4}}]}, final["changes"]
    assert final["transform_count"] == {"in": 3, "other": 3, "only_in_first": 1, "only_in_second": 1,
                                        "same": 1, "different": 1}, final["transform_count"]
    assert final["orders"] == ORDERS, "the lists themselves are left as they were"

    # A second run of the same workflow: new clock, new id, same everything else.
    again = output(run_to_end(base, "p59-order", payload), "changes")
    assert again["request_id"] != final["request_id"] and uuid.UUID(again["request_id"]).version == 4
    for field in ("shown", "tokyo", "due", "reminder", "waited", "digest", "fingerprint", "signature", "joined", "changes"):
        assert again[field] == final[field], field
    return run


def secrets(base, database, run):
    # The key's value is in no response and no row; its name is in the workflow, as written.
    everything = json.dumps([
        call(base, "/api/workflows/p59-order"), run, call(base, f"/api/runs/{run['id']}/events"),
        call(base, "/api/audit"), call(base, "/api/system/health")])
    assert KEY_VALUE not in everything
    assert KEY_NAME in json.dumps(call(base, "/api/workflows/p59-order"))
    for suffix in ("", "-wal"):
        file = Path(str(database) + suffix)
        assert not file.exists() or KEY_VALUE.encode() not in file.read_bytes(), file.name

    # A variable that is not set fails the step; it does not sign with an empty key.
    save(base, chain("p59-nokey", [transform("signature", operation="hash", value_path=["id"],
                                             key_env="PHASE59_NOT_SET", output_field="signature")]))
    failed = run_to_end(base, "p59-nokey", {"id": "A-17"})
    assert failed["state"] == "dead_letter" and not output(failed, "signature"), failed
    # A key typed where the name goes is refused at save.
    for bad in (KEY_VALUE, "lower_case", "WITH SPACE", ""):
        refused = save(base, chain("p59-badkey", [transform("signature", operation="hash", value_path=["id"],
                                                            key_env=bad, output_field="signature")]), status=400)
        assert KEY_VALUE not in json.dumps(refused)


def gating(base):
    # Every schema-28 operation is refused in an older document, with the schema it needs.
    seen = set()
    for node in PIPELINE:
        operation = node["transform"]["operation"]
        if operation in seen:
            continue
        seen.add(operation)
        for older in (26, 27):
            refused = save(base, chain("p59-old", [node], schema=older), status=400)
            assert refused["message"] == f"transform operation {operation} requires workflow schema_version 28", refused
    assert seen == {"date_now", "date_format", "date_add", "date_diff", "date_extract", "date_round", "hash",
                    "encode", "uuid", "merge_lists", "compare_lists"}, seen
    # Schema-27 and schema-26 documents with the operations they had still save and run.
    save(base, chain("p59-lists", [transform("top", operation="sort", array_path=["orders"], field="total", order="desc")], schema=27))
    run = run_to_end(base, "p59-lists", {"orders": ORDERS})
    assert run["state"] == "succeeded" and [row["id"] for row in output(run, "top")["orders"]] == [1, 3, 2], run
    save(base, chain("p59-older", [transform("only", operation="pick", keys=["orders"])], schema=26))
    assert run_to_end(base, "p59-older", {"orders": ORDERS, "noise": 1})["state"] == "succeeded"
    save(base, chain("p59-future", [PIPELINE[0]], schema=max_schema() + 1), status=400)

    path = ["order", "placed"]
    bad = [
        dict(operation="date_format", output_field="out"),
        dict(operation="date_format", value_path=path),
        dict(operation="date_format", value_path=path, output_field="out", utc_offset="Nowhere/Missing"),
        dict(operation="date_format", value_path=path, output_field="out", format="y" * 65),
        dict(operation="date_add", value_path=path, output_field="out", unit="day"),
        dict(operation="date_add", value_path=path, output_field="out", amount=1.5, unit="day"),
        dict(operation="date_add", value_path=path, output_field="out", amount=1, unit="fortnight"),
        dict(operation="date_diff", value_path=path, output_field="out", unit="day"),
        dict(operation="date_extract", value_path=path, output_field="out", part="era"),
        dict(operation="date_round", value_path=path, output_field="out"),
        dict(operation="hash", value_path=path, output_field="out", algorithm="md5"),
        dict(operation="hash", value_path=path, output_field="out", key="a literal key is not a field"),
        dict(operation="encode", value_path=path, output_field="out"),
        dict(operation="encode", value_path=path, output_field="out", codec="rot13"),
        dict(operation="uuid"),
        dict(operation="merge_lists", array_path=["a"], other_path=["b"]),
        dict(operation="merge_lists", array_path=["a"], other_path=["b"], mode="combine"),
        dict(operation="merge_lists", array_path=["a"], mode="append"),
        dict(operation="compare_lists", array_path=["a"], other_path=["b"], keys=["id"]),
        dict(operation="compare_lists", array_path=["a"], other_path=["b"], output_field="changes"),
    ]
    for binding in bad:
        body = json.dumps({"workflow": chain("p59-bad", [transform("bad", **binding)]), "expected_revision": None}).encode()
        try:
            urlopen(Request(base + "/api/workflows", body, {"Content-Type": "application/json"}, method="POST"), timeout=20)
        except HTTPError as error:
            assert error.code in (400, 422), (binding, error.code)
        else:
            raise AssertionError(("accepted", binding))
    call(base, "/api/workflows/p59-bad", status=404)


def failures(base):
    # What is not a date, not a text or not a list fails the step: no null is written in its place.
    cases = [
        (transform("out", operation="date_format", value_path=["at"], output_field="out"),
         [{"at": "soon"}, {"at": "2026-02-30"}, {"at": True}, {}]),
        (transform("out", operation="date_add", value_path=["at"], amount=9000, unit="year", output_field="out"),
         [{"at": "2026-01-01"}]),
        (transform("out", operation="date_diff", value_path=["at"], other_path=["end"], unit="day", output_field="out"),
         [{"at": "2026-01-01"}, {"at": "2026-01-01", "end": "later"}]),
        (transform("out", operation="hash", value_path=["at"], output_field="out"), [{}, {"at": None}]),
        (transform("out", operation="encode", value_path=["at"], codec="base64_decode", output_field="out"),
         [{"at": "not base64!"}, {"at": 5}, {"at": "/w=="}]),
        (transform("out", operation="merge_lists", array_path=["a"], other_path=["b"], mode="append"),
         [{"a": []}, {"a": [], "b": "rows"}]),
        (transform("out", operation="compare_lists", array_path=["a"], other_path=["b"], keys=["id"], output_field="out"),
         [{"b": []}]),
    ]
    for index, (node, payloads) in enumerate(cases):
        workflow_id = f"p59-fail-{index}"
        save(base, chain(workflow_id, [node]))
        for payload in payloads:
            run = run_to_end(base, workflow_id, payload)
            assert run["state"] == "dead_letter" and not output(run, "out"), (node["transform"], payload, run["state"])
    # Many-to-many matches stop before the result outgrows a step.
    save(base, chain("p59-blowup", [transform("out", operation="merge_lists", array_path=["a"], other_path=["b"],
                                              mode="combine", keys=["k"], output_field="out")]))
    rows = [{"k": 1}] * 150
    assert run_to_end(base, "p59-blowup", {"a": rows, "b": rows})["state"] == "dead_letter"
    # The same join on lists that match one to one succeeds.
    rows = [{"k": index} for index in range(150)]
    run = run_to_end(base, "p59-blowup", {"a": rows, "b": rows})
    assert run["state"] == "succeeded" and output(run, "out")["transform_count"] == {"in": 150, "other": 150, "out": 150}, run["state"]


def surfaces(base, binary, database, tmp, environment):
    health = call(base, "/api/system/health")
    assert health["schema_version"] == max_schema() >= 28 and health["node_kind_count"] == 28, health
    assert call(base, "/api/system/self-check", method="POST", payload={})["ok"] is True
    stored = call(base, "/api/workflows/p59-order")
    node = next(item for item in stored["workflow"]["nodes"] if item["id"] == "signature")
    assert node["transform"] == {"operation": "hash", "value_path": ["order", "id"], "key_env": KEY_NAME,
                                 "output_field": "signature"}, node
    # The headless CLI runs a schema-28 file through the same queue.
    document = tmp / "cli.json"
    document.write_text(json.dumps(chain("p59-cli", [PIPELINE[3], PIPELINE[11]])))
    done = subprocess.run(
        [str(binary), "run", "--workflow", str(document), "--input", json.dumps({"order": ORDER})],
        capture_output=True, text=True, timeout=60, env={**environment, "REDDINGTON_DB": str(database)})
    assert done.returncode == 0, (done.returncode, done.stdout[-400:], done.stderr[-400:])
    assert "2026-02-28T10:15:30-03:00" in done.stdout and KEY_VALUE not in done.stdout + done.stderr, done.stdout[-600:]
    expected = hmac.new(KEY_VALUE.encode(), ORDER["id"].encode(), hashlib.sha256).hexdigest()
    assert expected in done.stdout, done.stdout[-600:]


def main():
    binary = test_binary()
    os.environ[KEY_NAME] = KEY_VALUE
    os.environ.pop("PHASE59_NOT_SET", None)
    try:
        with TemporaryDirectory() as tmp:
            tmp = Path(tmp)
            database = tmp / "phase59.sqlite"
            with launch(binary, database) as base:
                run = pipeline(base)
                secrets(base, database, run)
                gating(base)
                failures(base)
                surfaces(base, binary, database, tmp, dict(os.environ))
    finally:
        os.environ.pop(KEY_NAME, None)
    print(json.dumps({"studio_phase59_dates_hash_lists": "passed"}))


if __name__ == "__main__":
    sys.exit(main())
