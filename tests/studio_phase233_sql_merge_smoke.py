"""Run a bounded SQL join per workflow item from Canvas and Chat."""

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
from studio_phase225_item_merge_smoke import CASES


QUERY = """SELECT json_extract(a.value, '$.value') AS source, json_extract(b.value, '$.match') AS matched
FROM input1 a JOIN input2 b ON json_extract(a.value, '$.key') = json_extract(b.value, '$.key')
ORDER BY a.position, b.position"""


def merge_node(query=QUERY):
    return transform("merge", operation="merge_sql", array_path=["left"], other_path=["right"],
                     output_field="merged", template=query, on_error="fail")


def check_items(base, workflow):
    run = run_to_end(base, workflow, {"items": CASES})
    assert run["state"] == "succeeded", run
    items = run["output"]["merge"]["items"]
    for index, (label, choice) in enumerate([["first", "one"], ["second", "two"]]):
        assert items[index]["json"]["merged"] == [{"source": label, "matched": choice}], run
        assert items[index]["paired"] == [{"node": "start", "port": "main", "index": index}], run


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--browser", action="store_true")
    args = parser.parse_args()
    with TemporaryDirectory() as root, launch(test_binary(), Path(root) / "sql.sqlite") as base:
        draft = item_graph("p233-sql", [transform("merge", operation="pick", keys=["left", "right"]) if args.browser else merge_node()])
        for index, node in enumerate(draft["nodes"]):
            node["position"] = {"x": 100 + 320 * index, "y": 180}
        save(base, draft)
        if args.browser:
            script = Path(__file__).parent / "e2e" / "phase233_sql_merge.cjs"
            subprocess.run(["node", str(script)], check=True, timeout=100,
                           env={**os.environ, "REDDINGTON_PHASE233_BASE": base, "REDDINGTON_PHASE233_QUERY": QUERY})
        check_items(base, draft["id"])
        rejected = item_graph("p233-sql-readonly", [merge_node("DELETE FROM input1")])
        save(base, rejected)
        run = run_to_end(base, rejected["id"], {"items": CASES})
        failed = step(run, "merge")
        assert run["state"] == "dead_letter" and "read-only SELECT" in failed["failure"], run
        assert failed["output"] is None
        collision = merge_node()
        collision["transform"]["output_field"] = "transform_count"
        save(base, item_graph("p233-sql-metadata", [collision]), status=400)
        check_items(base, draft["id"])

        chat = item_graph("p233-sql-chat", [{"id": "seed", "kind": "set", "fields": CASES[0]}, merge_node()])
        save(base, chat)
        session = thread(base, mode="workflow", workflow_id=chat["id"], provider_id=None)
        answer = call(base, f"/api/chat/sessions/{session}/messages", method="POST",
                      payload={"content": "Join the saved lists."})
        run = call(base, f"/api/runs/{answer['assistant']['run_id']}")
        assert run["state"] == "succeeded", run
        result = run["output"]["merge"]["items"]
        assert result[0]["json"]["merged"] == [{"source": "first", "matched": "one"}], run
        assert result[0]["paired"] == [{"node": "seed", "port": "main", "index": 0}], run
    print(json.dumps({"studio_phase233_sql_merge": "passed", "browser": args.browser}))


if __name__ == "__main__":
    main()
