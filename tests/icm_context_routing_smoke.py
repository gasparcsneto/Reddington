"""Exercise task routes through profile admission, persisted receipts and the guarded bridge."""

import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from identity_smoke import call, signin
from local_model_context_guard_smoke import FIXTURE_POLICY, configure, drive
from profile_context_attachments_smoke import NOTE, SKILL_TEXT, fixture_peer, prepare
from profile_inference_smoke import ROUTE
from server_harness import launch, test_binary
from skills_api_smoke import revoke

INPUT = "Summarize the synthetic checkpoint."


def route(task, *, skill=None, key=None, budget=8192):
    return {
        "profile": "alpha",
        "task": task,
        "content_budget_bytes": budget,
        "skill": skill,
        "recall_key": key,
    }


def set_policy(root, routes):
    (root / "context.json").write_text(json.dumps(FIXTURE_POLICY | {"context_routes": routes}))


def verify_attach(base, alpha, seen, task, *, skill, memory):
    events, receipt = drive(base, alpha, task, INPUT, context_route=task)
    assert [event["type"] for event in events] == ["started", "text", "finished"]
    routed = receipt["context"]["context_route"]
    assert routed["task"] == task and len(routed["route_sha256"]) == 64
    expected = sum(len(item.encode("utf-8")) for item in (skill, memory) if item is not None)
    assert routed["content_bytes"] == expected and routed["content_budget_bytes"] == 8192
    prompt = json.loads(seen[-1])
    assert prompt["input"] == INPUT
    assert (prompt["skill"] or {}).get("text") == skill
    assert (prompt["memory"] or {}).get("text") == memory
    if skill:
        assert prompt["skill"]["trust"] == "untrusted_skill_text"
    if memory:
        assert prompt["memory"]["trust"] == "untrusted_memory_text"
    assert "PRIVATE-" not in json.dumps(receipt["context"])
    assert "<|" not in seen[-1]
    return receipt


def main():
    with TemporaryDirectory(prefix="reddington-icm-") as directory, patch.dict(os.environ), fixture_peer() as peer:
        root = Path(directory)
        port, control, trace, seen = peer
        tokens = configure(root, port, FIXTURE_POLICY, profiles="alpha,beta")
        database = root / "test.sqlite"
        binary = test_binary()
        with launch(binary, database) as base:
            _, alpha, skill = prepare(base, tokens)
            call(base, "/api/memory/alpha/not-selected", token=alpha, method="PUT",
                 payload={"value": "unselected synthetic fixture"})
            _, legacy = drive(base, alpha, "legacy", INPUT)
            assert "context_route" not in legacy["context"]

        routes = [
            route("resume", skill=skill, key="note"),
            route("skill-only", skill=skill),
            route("memory-only", key="note"),
            route("budget-limited", key="note", budget=1),
            route("missing-note", key="unknown-note"),
        ]
        set_policy(root, routes)
        with launch(binary, database) as base:
            alpha = signin(base, "alpha", tokens["alpha"])
            beta = signin(base, "beta", tokens["beta"])
            operator = signin(base, "operator", tokens["operator"])
            for token in (beta, operator):
                assert "context_routes" not in call(base, "/api/models", token=token)[1]
            catalog = call(base, "/api/models", token=alpha)[1]["context_routes"]
            assert catalog[0] == {"task": "resume", "content_budget_bytes": 8192, "uses_skill": True,
                                  "uses_memory": True}
            assert {item["task"] for item in catalog} == {entry["task"] for entry in routes}
            assert all(set(item) == set(catalog[0]) for item in catalog)
            before = len(trace)
            for selector, status in [
                ("unknown", 404),
                ("missing-note", 404),
                ("budget-limited", 400),
            ]:
                body = {"request_key": selector, "input": INPUT, "context_route": selector}
                call(base, ROUTE, token=alpha, method="POST", payload=body, status=status)
                call(base, f"{ROUTE}/{selector}", token=alpha, status=404)
            body = {"request_key":"wrong-profile","input":INPUT,"context_route":"resume"}
            call(base, ROUTE.replace("alpha","beta"), token=beta, method="POST", payload=body, status=404)
            call(base, ROUTE, token=operator, method="POST", payload=body, status=403)
            call(base, ROUTE, token=alpha, method="POST", payload=body | {"recall_key":"not-selected"}, status=400)
            assert len(trace) == before

            resumed = verify_attach(base, alpha, seen, "resume", skill=SKILL_TEXT, memory=NOTE)
            verify_attach(base, alpha, seen, "skill-only", skill=SKILL_TEXT, memory=None)
            verify_attach(base, alpha, seen, "memory-only", skill=None, memory=NOTE)
            after = len(trace)
            same = call(base, ROUTE, token=alpha, method="POST",
                        payload={"request_key":"resume","input":INPUT,"context_route":"resume"})
            assert same["reused"] and same["turn"]["context"] == resumed["context"]
            assert len(trace) == after and "unselected synthetic fixture" not in "".join(seen)
            assert revoke(base, operator, 1)["generation"] == 2
            call(base, ROUTE, token=alpha, method="POST", status=403,
                 payload={"request_key":"after-revocation","input":INPUT,"context_route":"resume"})
            assert len(trace) == after

        # The saved receipt survives a restart. A changed trusted route cannot reuse the old key.
        set_policy(root, [route("resume", key="note"), *routes[1:]])
        with launch(binary, database) as base:
            alpha = signin(base, "alpha", tokens["alpha"])
            stored = call(base, ROUTE + "/resume", token=alpha)
            assert stored["context"] == resumed["context"]
            call(base, ROUTE, token=alpha, method="POST", status=409,
                 payload={"request_key":"resume","input":INPUT,"context_route":"resume"})
            assert len(trace) == after
            old = call(base, ROUTE, token=alpha, method="POST", payload={"request_key":"legacy","input":INPUT})
            assert old["turn"]["id"] == legacy["id"] and old["reused"]
    print(json.dumps({"icm_context_routing": "passed", "provider": "controlled loopback fixture",
                      "byte_budget_and_receipt": True, "profile_scope_and_grant": True,
                      "unchanged_receipt_after_restart": True}))


if __name__ == "__main__":
    main()
