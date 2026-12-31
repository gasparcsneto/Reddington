"""Local callback acknowledgements and durable deadlines for Studio forms."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
import time
from urllib.error import HTTPError
from urllib.request import Request, urlopen
from unittest.mock import patch

from identity_smoke import auth_file, call, signin
from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import chain
from studio_phase175_wait_resume_smoke import ended, save, sleeping, start
from studio_phase226_signal_wait_smoke import signal_flow
from studio_phase236_wait_webhook_smoke import begin, grant, issue, management, until


def callback(base, run, token):
    request = Request(f"{base}/api/webhooks/local/v1/waits/{run}/pause", b'{"from_callback": true}',
                      headers={"Authorization": f"Bearer {token}", "Content-Type": "application/json"},
                      method="POST")
    try:
        response = urlopen(request, timeout=8)
    except HTTPError as error:
        response = error
    with response:
        assert response.headers.get("Cache-Control") == "no-store"
        raw = response.read()
        assert token.encode() not in raw
        return response.status, json.loads(raw) if raw else None


def callback_options(base, operator):
    save(base, signal_flow("p244-receipt"), operator)
    run = begin(base, operator, "p244-receipt")
    token, verifier = issue()
    request = {"workspace_id": "default", "verifier": verifier, "ttl_ms": 60_000}
    for invalid in ({"status": 204, "body": {"wrong": True}}, {"status": 404, "body": {}},
                    {"status": 200}, {"status": 202, "body": {"oversized": "r" * 4096}},
                    {"status": 202, "body": {"echo": f"prefix{token}suffix"}}):
        call(base, management(run), token=operator, method="PUT", status=400,
             payload={**request, "response": invalid})
    ack = {"recorded": True, "source": "operator-configured acknowledgement"}
    call(base, management(run), token=operator, method="PUT", status=201,
         payload={**request, "response": {"status": 202, "body": ack}})
    with ThreadPoolExecutor(max_workers=2) as pool:
        answers = list(pool.map(lambda _: callback(base, run, token), range(2)))
    assert sorted(status for status, _ in answers) == [202, 401], answers
    assert next(body for status, body in answers if status == 202) == ack, answers
    step = next(item for item in ended(base, run, operator)["steps"] if item["node_id"] == "pause")
    assert step["output"]["resumed"]["body"] == {"from_callback": True}, step


def form_flow(name, action="cancel", millis=3000, require=False):
    binding = {"title": "Delivery confirmation", "require_decision": require,
               "fields": [{"key": "answer", "label": "Answer", "field_type": "text", "required": True}]}
    if millis is not None:
        binding["deadline"] = {"after_ms": millis, "action": action}
    return chain(name, [{"id": "review", "kind": "human_input", "human_input": binding,
                         "position": {"x": 320, "y": 180}},
                        {"id": "done", "kind": "set", "fields": {"continued": True}}], schema=32)


def pending(base, operator, run):
    deadline = time.monotonic() + 8
    while time.monotonic() < deadline:
        result = call(base, f"/api/human-tasks?run_id={run}", token=operator)
        if result:
            assert len(result) == 1 and result[0]["expires_at"] > result[0]["created_at"], result
            return result[0]
        time.sleep(0.03)
    raise AssertionError(f"Form for execution {run} did not open")


def answer(base, operator, task, status=200, value="Approved input"):
    return call(base, f"/api/human-tasks/{task['id']}/respond", token=operator, method="POST", status=status,
                payload={"decision": "submit", "values": {"answer": value}})


def arm_forms(base, operator):
    with_approval = form_flow("p244-expire-cancel", require=True)
    wait = next(n for n in signal_flow("fixture")["nodes"] if n["id"] == "pause")
    with_approval["nodes"].extend([wait, {**wait, "id": "form-gate"}])
    with_approval["edges"][0]["from"] = "form-gate"
    with_approval["edges"].append({"from": "start", "from_port": "main", "to": "pause", "to_port": "main"})
    with_approval["edges"].append({"from": "start", "from_port": "main", "to": "form-gate", "to_port": "main"})
    for flow in (form_flow("p244-expire-continue", "continue"), with_approval,
                 form_flow("p244-earlier", millis=20_000)):
        save(base, flow, operator)
    call(base, "/api/workflows", token=operator, method="POST", status=400,
         payload={"workflow": form_flow("p244-reject-timeout-approval", "continue", require=True)})
    early = start(base, "p244-earlier", token=operator)
    answer(base, operator, pending(base, operator, early))
    assert ended(base, early, operator)["state"] == "succeeded"
    continuing = start(base, "p244-expire-continue", token=operator)
    cancelling = start(base, "p244-expire-cancel", token=operator)
    until(base, cancelling, operator, "sleeping")
    token, verifier = issue()
    grant(base, cancelling, operator, verifier)
    sleeping(base, cancelling, node="form-gate", token=operator)
    call(base, f"/api/runs/{cancelling}/waits/form-gate/resume", method="POST", token=operator, payload={})
    return pending(base, operator, continuing), pending(base, operator, cancelling), token


def form_recovery(binary, database, token, continuing, cancelling, sibling_token):
    end = max(continuing["expires_at"], cancelling["expires_at"]) / 1000
    time.sleep(max(0.05, end - time.time() + 0.05))
    with launch(binary, database, worker_mode="external") as base:
        operator = signin(base, "operator", token)
        answer(base, operator, continuing, status=409)
        task = call(base, f"/api/human-tasks/{continuing['id']}", token=operator)
        assert task["status"] == "responded" and task["decision"] == "timeout", task
        answer(base, operator, continuing, status=409)
    with launch(binary, database) as base:
        operator = signin(base, "operator", token)
        continued = ended(base, continuing["run_id"], operator)
        assert continued["state"] == "succeeded", continued
        review = next(item for item in continued["steps"] if item["node_id"] == "review")
        assert review["output"]["decision"] == "timeout" and review["output"]["values"] == {}, review
        cancelled = ended(base, cancelling["run_id"], operator)
        assert cancelled["state"] == "cancelled", cancelled
        assert next(item for item in cancelled["steps"] if item["node_id"] == "done")["attempt"] == 0
        assert callback(base, cancelling["run_id"], sibling_token)[0] == 401
        task = call(base, f"/api/human-tasks/{cancelling['id']}", token=operator)
        assert task["status"] == "cancelled" and task["decision"] == "timeout", task


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--browser", action="store_true")
    options = parser.parse_args()
    with TemporaryDirectory() as folder, patch.dict(os.environ):
        root = Path(folder)
        database = root / "runs.sqlite"
        authority = root / "authority.json"
        token = auth_file(authority)["operator"]
        os.environ.update(REDDINGTON_AUTH_FILE=str(authority), REDDINGTON_WORKFLOW_WEBHOOKS="local")
        binary = test_binary()
        with launch(binary, database) as base:
            operator = signin(base, "operator", token)
            if options.browser:
                save(base, form_flow("p244-browser", millis=None), operator)
                subprocess.run(["node", str(Path(__file__).parent / "e2e" / "phase244_form_deadlines.cjs")],
                               check=True, timeout=70, env={**os.environ, "REDDINGTON_PHASE244": json.dumps({
                                   "base": base, "auth": token,
                               })})
            else:
                callback_options(base, operator)
                armed = arm_forms(base, operator)
        if not options.browser:
            form_recovery(binary, database, token, *armed)
    print(json.dumps({"studio_phase244_form_deadlines": "passed", "browser": options.browser}))


if __name__ == "__main__":
    main()
