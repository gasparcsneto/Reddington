"""Exercise absolute and bounded signal waits against an authenticated local server."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
from subprocess import run
from tempfile import TemporaryDirectory
from time import sleep, time_ns
from unittest.mock import patch

from identity_smoke import auth_file, call, signin
from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import chain, step
from studio_phase175_wait_resume_smoke import after, ended, pause, save, sleeping, start
from studio_phase236_wait_webhook_smoke import delivery, grant, issue


def now_ms():
    return time_ns() // 1_000_000


def wait_node(**settings):
    return {"id": "pause", "kind": "wait", "node_version": 3, **settings}


def saved_wait(base, owner, workflow, node):
    return save(base, chain(workflow, [node, after()], schema=32), owner)


def wait_view(base, owner, run_id):
    return step(sleeping(base, run_id, token=owner), "pause")


def verify_model(base, owner):
    for index, node in enumerate((
        wait_node(wait_until_ms=0),
        wait_node(wait_until_ms=253402300800000),
        wait_node(wait_until_ms=200, wait_ms=10),
        {**wait_node(wait_until_ms=200), "node_version": 2},
        {**wait_node(wait_for_signal=True, wait_ms=250), "node_version": 2},
        {**wait_node(wait_until_ms=200), "kind": "set"},
    )):
        call(base, "/api/workflows", token=owner, method="POST", status=400,
             payload={"workflow": chain(f"bad-wait-{index}", [node, after()], schema=32)})


def verify_first_run(base, owner):
    verify_model(base, owner)
    old = now_ms() - 2000
    saved_wait(base, owner, "already-due", wait_node(wait_until_ms=old))
    immediate = ended(base, start(base, "already-due", {"subject": "before"}, owner), owner)
    assert immediate["state"] == "succeeded" and immediate["output"]["after"]["subject"] == "before"
    assert "resumed" not in immediate["output"]["after"]
    receipt = call(base, f"/api/runs/{immediate['id']}/events", token=owner)
    assert [entry["wake_ms"] for entry in receipt if entry["kind"] == "step.wait_elapsed"] == [old]

    inferred = wait_node(wait_for_signal=True, wait_ms=60000)
    del inferred["node_version"]
    saved_wait(base, owner, "signal-wait-with-deadline", inferred)
    chat = call(base, "/api/chat/sessions", token=owner, method="POST", status=201,
                payload={"title": "Deadline", "mode": "workflow",
                         "workflow_id": "signal-wait-with-deadline"})
    chat = chat.get("session", chat)
    message = call(base, f"/api/chat/sessions/{chat['id']}/messages", token=owner, method="POST",
                   payload={"content": "Wait until the signal deadline."})["assistant"]
    delivered = message["run_id"]
    finite = wait_view(base, owner, delivered)
    assert finite["wait_for_signal"] and finite["wake_ms"] > now_ms()
    assert "waiting for a signal or its deadline" in message["content"]
    token, digest = issue()
    expires = grant(base, delivered, owner, digest, ttl=120000)
    assert expires["expires_ms"] == finite["wake_ms"], expires
    with ThreadPoolExecutor(max_workers=2) as pool:
        answers = list(pool.map(lambda _: delivery(base, delivered, token, b'{"reading":17}'), range(2)))
    assert sorted(answers) == [204, 401], answers
    result = ended(base, delivered, owner)
    assert result["output"]["after"]["resumed"]["body"] == {"reading": 17}
    assert result["output"]["after"]["resumed"]["by"] == "call"

    saved_wait(base, owner, "at-utc-in-chat", wait_node(wait_until_ms=now_ms() + 60000))
    scheduled_chat = call(base, "/api/chat/sessions", token=owner, method="POST", status=201,
                          payload={"title": "UTC wait", "mode": "workflow", "workflow_id": "at-utc-in-chat"})
    scheduled_chat = scheduled_chat.get("session", scheduled_chat)
    scheduled = call(base, f"/api/chat/sessions/{scheduled_chat['id']}/messages", token=owner,
                     method="POST", payload={"content": "Wait for the scheduled time."})["assistant"]
    assert "scheduled to resume at a UTC date" in scheduled["content"]
    assert wait_view(base, owner, scheduled["run_id"])["wake_ms"] > now_ms()

    until = now_ms() + 3500
    saved_wait(base, owner, "at-utc", wait_node(wait_until_ms=until))
    absolute = start(base, "at-utc", {"subject": "durable"}, owner)
    assert wait_view(base, owner, absolute)["wake_ms"] == until
    grant(base, absolute, owner, issue()[1], status=409)

    saved_wait(base, owner, "absolute-signal-limit", wait_node(wait_for_signal=True, wait_until_ms=until))
    limited = start(base, "absolute-signal-limit", {"subject": "late signal"}, owner)
    token, digest = issue()
    assert wait_view(base, owner, limited)["wait_for_signal"]
    assert grant(base, limited, owner, digest)["expires_ms"] == until
    return until, absolute, limited, token


def verify_recovery(database, owner_pass, until, absolute, limited, token):
    sleep(max(0, (until - now_ms()) / 1000) + 0.035)
    binary = test_binary()
    with launch(binary, database, worker_mode="external") as base:
        owner = signin(base, "operator", owner_pass)
        assert wait_view(base, owner, limited)["wake_ms"] == until
        delivery(base, limited, token, status=401)
        call(base, f"/api/runs/{limited}/waits/pause/resume", token=owner,
             method="POST", payload={"subject": "too late"}, status=409)
    with launch(binary, database) as base:
        owner = signin(base, "operator", owner_pass)
        ordinary = ended(base, absolute, owner)
        assert ordinary["state"] == "succeeded" and ordinary["output"]["after"]["subject"] == "durable"
        resumed = ended(base, limited, owner)
        after_wait = resumed["output"]["after"]
        assert after_wait["subject"] == "late signal"
        assert after_wait["resumed"]["by"] == "deadline" and after_wait["resumed"]["body"] is None
        assert after_wait["resumed"]["at_ms"] >= until
        events = call(base, f"/api/runs/{limited}/events", token=owner)
        assert sum(entry["kind"] == "step.wait_elapsed" for entry in events) == 1
        assert all(entry["kind"] != "step.wait_resumed" for entry in events)
        delivery(base, limited, token, status=401)


def browser_smoke(database, credential, binary):
    with launch(binary, database) as base:
        owner = signin(base, "operator", credential)
        document = chain("configure-wait-deadlines", [pause(), after()], schema=32)
        for i, node in enumerate(document["nodes"]):
            node["position"] = {"x": 100 + i * 320, "y": 180}
        save(base, document, owner)
        script = Path(__file__).parent / "e2e" / "phase239_wait_deadlines.cjs"
        environment = {**os.environ, "REDDINGTON_PHASE239": json.dumps({"base": base, "auth": credential})}
        run(["node", str(script)], env=environment, check=True, timeout=100)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--browser", action="store_true")
    options = parser.parse_args()
    with TemporaryDirectory() as folder, patch.dict(os.environ):
        root = Path(folder)
        authority = root / "members.json"
        accounts = auth_file(authority)
        os.environ.update(REDDINGTON_AUTH_FILE=str(authority), REDDINGTON_WORKFLOW_WEBHOOKS="local")
        database = root / "wait.sqlite"
        binary = test_binary()
        with launch(binary, database) as base:
            owner = signin(base, "operator", accounts["operator"])
            observed = verify_first_run(base, owner)
        verify_recovery(database, accounts["operator"], *observed)
        if options.browser:
            browser_smoke(root / "browser.sqlite", accounts["operator"], binary)
    print(json.dumps({"studio_phase239_wait_deadlines": "passed", "browser": options.browser}))


if __name__ == "__main__":
    main()
