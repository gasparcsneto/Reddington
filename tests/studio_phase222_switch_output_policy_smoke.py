"""Check first-port synthesis and lineage against the real runtime and editor."""

import argparse
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, run_to_end, save, step
from studio_phase183_thread_title_smoke import thread
from studio_phase217_item_switch_smoke import native


def switch_flow(key, *, discard=True, once=False, always=True, route_errors=False):
    flow = native(key, once=once, always=always)
    decision = flow["nodes"][1]
    decision["switch"]["item_routing"] = "discard_unmatched" if discard else "first_output"
    if discard:
        flow["nodes"].pop()
        flow["edges"].pop()
    if route_errors:
        decision["on_error"] = "route_error"
        flow["nodes"].append({"id": "out-error", "kind": "set",
                              "fields": {"route": "handled"},
                              "position": {"x": 760, "y": 400}})
        flow["edges"].append({"from": "edit", "from_port": "error",
                              "to": "out-error", "to_port": "main"})
    return flow


def dropped_inputs():
    return {"items": [{"class": "ordinary"}, {"class": "routine"}]}


def run_checks(base):
    invalid = native("invalid-switch-item-routing")
    invalid["nodes"][1]["switch"]["item_routing"] = "discard_unmatched"
    assert "invalid source port" in json.dumps(save(base, invalid, status=400))
    invalid["nodes"].pop()
    invalid["edges"].pop()
    invalid.pop("item_mode")
    assert "switch item routing requires item mode" in json.dumps(save(base, invalid, status=400))

    key = "switch-discard-unmatched"
    save(base, switch_flow(key))
    neither = run_to_end(base, key, dropped_inputs())
    expected = [{"node": "start", "port": "main", "index": index} for index in range(2)]
    assert step(neither, "edit")["output"]["items"] == [
        {"json": {}, "port": "fast", "paired": expected}
    ], neither
    assert neither["output"]["out-fast"]["items"][0]["json"] == {"route": "fast"}

    mixed = run_to_end(base, key, {"items": [
        {"class": "ordinary"}, {"class": "urgent", "kept": True}
    ]})
    expected_input = step(mixed, "start")["output"]["items"][1]["json"]
    assert step(mixed, "edit")["output"]["items"] == [{
        "json": expected_input, "port": "fast", "paired": expected[1:],
    }], mixed
    empty = run_to_end(base, key, {"items": []})
    assert step(empty, "edit")["output"]["items"] == [{"json": {}, "port": "fast", "paired": []}]

    save(base, switch_flow("switch-output-once", once=True))
    result = run_to_end(base, "switch-output-once", {"items": [{"class": "ordinary"}, {"class": "urgent"}]})
    assert step(result, "edit")["output"]["items"] == [
        {"json": {}, "port": "fast", "paired": expected[:1]}
    ], result
    save(base, switch_flow("switch-no-synthetic-item", always=False))
    result = run_to_end(base, "switch-no-synthetic-item", dropped_inputs())
    assert step(result, "out-fast")["state"] == "skipped", result

    save(base, switch_flow("switch-first-output", discard=False))
    with_fallback = run_to_end(base, "switch-first-output", dropped_inputs())
    assert step(with_fallback, "out-fast")["state"] == "skipped", with_fallback
    assert len(with_fallback["output"]["out-rest"]["items"]) == 2
    no_input = run_to_end(base, "switch-first-output", {"items": []})
    assert step(no_input, "out-rest")["state"] == "skipped", no_input
    assert no_input["output"]["out-fast"]["items"][0]["json"] == {"route": "fast"}

    save(base, switch_flow("switch-output-errors", route_errors=True))
    success = run_to_end(base, "switch-output-errors", dropped_inputs())
    assert step(success, "out-error")["state"] == "skipped", success
    # The root can store this batch. The immediate-parent links push the
    # Switch input above the 64 KiB cap, exercising the saved error route.
    failure = run_to_end(base, "switch-output-errors", {"items": [{"label": "a" * 150}] * 256})
    assert step(failure, "out-fast")["state"] == "skipped"
    handled = failure["output"]["out-error"]["items"]
    assert len(handled) == 1 and handled[0]["json"]["route"] == "handled"
    assert handled[0]["json"]["routed_port"] == "error"

    session = thread(base, mode="workflow", workflow_id=key, provider_id=None)
    reply = call(base, f"/api/chat/sessions/{session}/messages", method="POST",
                 payload={"content": "Run the workflow with this message."})["assistant"]
    chat = call(base, f"/api/runs/{reply['run_id']}")
    assert chat["state"] == "succeeded", chat
    assert chat["output"]["out-fast"]["items"][0]["json"] == {"route": "fast"}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--browser", action="store_true")
    args = parser.parse_args()
    with TemporaryDirectory() as folder:
        with launch(test_binary(), Path(folder) / "switch-output-policy.sqlite") as base:
            if args.browser:
                workflow = switch_flow("switch-output-editor", route_errors=True, always=False)
                del workflow["nodes"][1]["switch"]["item_routing"]
                save(base, workflow)
                script = Path(__file__).parent / "e2e" / "phase222_switch_output_policy.cjs"
                subprocess.run(["node", str(script)], check=True, timeout=100,
                               env={**os.environ, "REDDINGTON_PHASE222_BASE": base})
                browser_run = run_to_end(base, workflow["id"], dropped_inputs())
                assert browser_run["output"]["out-fast"]["items"][0]["json"] == {"route": "fast"}
            run_checks(base)
    print(json.dumps({"studio_phase222_switch_output_policy": "passed", "browser": args.browser}))


if __name__ == "__main__":
    main()
