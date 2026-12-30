"""Run bounded list joins inside individual workflow items."""

import argparse
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, run_to_end, save, step, transform
from studio_phase183_thread_title_smoke import thread
from studio_phase207_item_settings_smoke import item_graph

CASES = [
    {"left": [{"key": "same", "value": "first"}], "right": [{"key": "same", "match": "one"}]},
    {"left": [{"key": "same", "value": "second"}], "right": [{"key": "same", "match": "two"}]},
]


def shared_merge(mode="combine"):
    return transform("merge", operation="merge_lists", array_path=["left"], other_path=["right"],
                     mode=mode, keys=["key"], output_field="merged", on_error="fail")


def check_item_flows(base):
    combine = item_graph("merge-items", [shared_merge()])
    save(base, combine)
    result = run_to_end(base, combine["id"], {"items": CASES})
    assert result["state"] == "succeeded", result
    items = result["output"]["merge"]["items"]
    assert [item["json"]["merged"] for item in items] == [
        [{"key": "same", "value": "first", "match": "one"}],
        [{"key": "same", "value": "second", "match": "two"}],
    ]
    assert [item["paired"] for item in items] == [
        [{"node": "start", "port": "main", "index": index}] for index in range(2)
    ]

    append_node = shared_merge("append")
    append_node.update(execute_once=True, always_output_data=True)
    append = item_graph("append-first-merge-item", [append_node])
    save(base, append)
    one = run_to_end(base, append["id"], {"items": CASES})["output"]["merge"]["items"]
    assert len(one) == 1 and one[0]["json"]["merged"] == CASES[0]["left"] + CASES[0]["right"]
    empty = run_to_end(base, append["id"], {"items": []})["output"]["merge"]["items"]
    assert empty == [{"json": {}, "paired": []}]

    big = {"left": [{"key": "same", "padding": "w" * 40_000}],
           "right": [{"key": "same"}, {"key": "same"}]}
    limited = run_to_end(base, combine["id"], {"items": [big]})
    assert limited["state"] == "dead_letter", limited["state"]
    actual = step(limited, "merge")
    assert actual["output"] is None and "merge_lists joined rows exceed" in actual["failure"]

    chat_flow = item_graph("merge-items-chat", [
        {"id": "seed", "kind": "set", "fields": CASES[0]}, shared_merge()
    ])
    save(base, chat_flow)
    session = thread(base, mode="workflow", workflow_id=chat_flow["id"], provider_id=None)
    reply = call(base, f"/api/chat/sessions/{session}/messages", method="POST",
                 payload={"content": "Run the saved merge."})["assistant"]
    chat = call(base, f"/api/runs/{reply['run_id']}")
    assert chat["state"] == "succeeded", chat
    merged = chat["output"]["merge"]["items"][0]
    assert merged["json"]["merged"] == [{"key": "same", "value": "first", "match": "one"}]
    assert merged["paired"] == [{"node": "seed", "port": "main", "index": 0}]


def check_browser(base):
    workflow = item_graph("edit-merge-items", [transform("merge", operation="pick", keys=["left", "right"])])
    for index, node in enumerate(workflow["nodes"]):
        node["position"] = {"x": 100 + 330 * index, "y": 180}
    save(base, workflow)
    script = Path(__file__).parent / "e2e" / "phase225_item_merge.cjs"
    subprocess.run(["node", str(script)], check=True, timeout=100,
                   env={**os.environ, "REDDINGTON_PHASE225_BASE": base})
    result = run_to_end(base, workflow["id"], {"items": CASES})
    assert result["state"] == "succeeded", result
    assert [item["json"]["merged"][0]["match"] for item in result["output"]["merge"]["items"]] == ["one", "two"]


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--browser", action="store_true")
    args = parser.parse_args()
    with TemporaryDirectory() as folder, launch(test_binary(), Path(folder) / "merge.sqlite") as base:
        if args.browser:
            check_browser(base)
        check_item_flows(base)
    print(json.dumps({"studio_phase225_item_merge": "passed", "browser": args.browser}))


if __name__ == "__main__":
    main()
