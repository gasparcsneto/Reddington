"""Operator-only failure-handler bindings and local delivery through a real worker."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
import json
import os
from pathlib import Path
import sqlite3
from tempfile import TemporaryDirectory
from unittest.mock import patch
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from effects_smoke import sink
from identity_smoke import auth_file, call, signin
from server_harness import launch, test_binary
from workflow_call_smoke import child
from workflow_expressions_smoke import field, workflow
from workflow_schedule_api_smoke import wait_for, wait_run

BINDING = "/api/workflows/source/revisions/1/failure-handler"
EVENTS = BINDING + "/events"


def update(revision, generation):
    return {"expected_generation": generation, "change": {
        "command": "bind", "target": {"id": "child", "revision": revision},
    }}


def compete(base, token):
    payload = json.dumps(update(1, 0)).encode()

    def send():
        request = Request(base + BINDING, data=payload, method="PUT",
                          headers={"Authorization": f"Bearer {token}", "Content-Type": "application/json"})
        try:
            response = urlopen(request, timeout=5)
        except HTTPError as error:
            response = error
        with response:
            assert response.headers["Cache-Control"] == "no-store"
            return response.status, json.load(response)

    with ThreadPoolExecutor(max_workers=2) as pool:
        operations = [pool.submit(send), pool.submit(send)]
        first, second = sorted((result.result() for result in operations), key=lambda result: result[0])
    assert first == (200, {"source": {"id":"source","revision":1}, "target": {"id":"child","revision":1},
                           "generation":1, "enabled":True})
    assert second[0] == 409


def submit(base, operator, key):
    return call(base, "/api/runs", token=operator, method="POST", status=202, payload={
        "workflow_id":"source", "revision":1, "idempotency_key":key, "input":{"note":"redact this fixture"},
    })["run_id"]


def delivery(base, token, source, expected):
    def poll():
        run = call(base, f"/api/runs/{source}", token=token)
        scope = run.get("failure_delivery")
        return run if scope and scope["state"] == expected else None

    return wait_for(poll, f"source run did not reach {expected}")


def init(base, tokens):
    operator = signin(base, "operator", tokens["operator"])
    profile = signin(base, "alpha", tokens["alpha"])
    for document in (workflow({"required": field("absent")}) | {"id":"source"}, child(314)):
        call(base, "/api/workflows", token=operator, method="POST", status=201, payload={"workflow":document})
    call(base, BINDING, status=401)
    call(base, BINDING, token=profile, status=403)
    call(base, EVENTS, token=profile, status=403)
    call(base, BINDING, token=profile, method="PUT", payload=update(1,0), status=403)
    call(base, BINDING.replace("/1/", "/not-a-revision/"), token=operator, status=400)
    assert call(base, BINDING, token=operator) is None
    call(base, BINDING, token=operator, method="PUT",
         payload={"expected_generation":0, "change":{"command":"revoke"}}, status=404)
    compete(base, operator)
    call(base, BINDING, token=operator, method="PUT", payload=update(1,-1), status=400)
    call(base, EVENTS + "?after=missing", token=operator, status=400)
    call(base, EVENTS + "?limit=0", token=operator, status=400)
    call(base, "/api/workflows", token=operator, method="POST", status=201,
         payload={"workflow":child(999), "expected_revision":1})
    return operator, profile


def verify_handler(base, operator, profile, source, revision, stamp):
    root = delivery(base, operator, source, "admitted")
    assert root["state"] == "dead_letter"
    link = root["failure_delivery"]
    assert link["target"] == {"id":"child","revision":revision}
    handler = link["handler_run"]
    observed = wait_run(base, operator, handler)
    assert observed["failure_source"] == source and "failure_delivery" not in observed
    assert observed["revision"] == revision and observed["output"]["leaf"]["value"] == stamp
    expected = {"version":1,"source_run":source,"workflow":"source","revision":1,
                "node":"calculate","reason":"expression_missing","failed_ms":root["finished_ms"]}
    assert observed["input"] == expected
    event, = [record for record in call(base, f"/api/runs/{source}/events", token=operator)
              if record["kind"] == "handler.admitted"]
    assert event["related_run"] == handler
    call(base, f"/api/runs/{source}", token=profile, status=403)
    call(base, f"/api/runs/{handler}/replay", token=operator, method="POST", payload={}, status=403)
    call(base, "/api/effects", token=operator, method="POST", status=403, payload={
        "run_id":handler, "turn_id":1, "request_key":"effect", "reservation":"slot",
    })
    return handler


def main():
    with TemporaryDirectory(prefix="reddington-failure-handler-api-") as directory, patch.dict(os.environ):
        root = Path(directory)
        authority, database = root/"auth.json", root/"workflow.sqlite"
        tokens = auth_file(authority)
        effect_socket, policy = root/"fx.sock", root/"effects.json"
        policy.write_text(json.dumps({"socket":str(effect_socket),"replay_safe":True,"grants":[
            {"profile":"alpha","workflow":"child","revision":1,"tool":"local.reservation","compensate":False},
            {"profile":"alpha","workflow":"child","revision":2,"tool":"local.reservation","compensate":False},
        ]}))
        os.environ.update(REDDINGTON_AUTH_FILE=str(authority), REDDINGTON_EFFECTS_POLICY=str(policy))
        binary = test_binary()
        with sink(effect_socket) as peer:
            with launch(binary,database,worker_mode="external") as base, launch(binary,database,("worker",)):
                operator, profile = init(base,tokens)
                first = submit(base,operator,"first")
                old_handler = verify_handler(base,operator,profile,first,1,314)
                with closing(sqlite3.connect(database)) as fixture:
                    fixture.executescript("""
                        CREATE TRIGGER hold_handler_admission BEFORE UPDATE ON workflow_failure_deliveries
                        WHEN NEW.state='admitted' BEGIN SELECT raise(ABORT,'controlled hold'); END;
                    """)
                second = submit(base,operator,"second")
                delivery(base,operator,second,"pending")
                revoke = {"expected_generation":1, "change":{"command":"revoke"}}
                off = call(base,BINDING,token=operator,method="PUT",payload=revoke)
                assert off["generation"] == 2 and not off["enabled"]
                assert call(base,BINDING,token=operator) == off
                call(base,BINDING,token=operator,method="PUT",payload=revoke,status=409)
                assert delivery(base,operator,second,"disarmed")["failure_delivery"].get("handler_run") is None
                with closing(sqlite3.connect(database)) as fixture:
                    fixture.execute("DROP TRIGGER hold_handler_admission")
                assert call(base,BINDING,token=operator,method="PUT",payload=update(2,2))["generation"] == 3
            with launch(binary,database,worker_mode="external") as base, launch(binary,database,("worker",)):
                operator = signin(base,"operator",tokens["operator"])
                profile = signin(base,"alpha",tokens["alpha"])
                third = submit(base,operator,"third")
                new_handler = verify_handler(base,operator,profile,third,2,999)
                handlers = call(base,"/api/workflows/child/runs",token=operator)
                assert {run["id"] for run in handlers} == {old_handler,new_handler}
                assert delivery(base,operator,second,"disarmed")["state"] == "dead_letter"
                one = call(base,EVENTS+"?limit=1",token=operator)
                assert one["items"][0]["generation"] == 1 and one["next_after"] == one["items"][0]["sequence"]
                last = call(base,EVENTS+f"?after={one['next_after']}",token=operator)
                assert [(event["generation"],event["enabled"],event["actor"]) for event in last["items"]] == [
                    (2,False,"operator"),(3,True,"operator"),
                ]
                assert last["next_after"] is None
                assert not peer.received
    print(json.dumps({"workflow_failure_handler_api":"passed","operator_only":True,
                      "revocation_fences_pending_delivery":True,"handler_pins_after_restart":True}))


if __name__ == "__main__":
    main()
