"""Persist and filter run metadata, and calculate savings from real run timestamps."""

import argparse
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase192_run_annotations_smoke import EMPTY, annotation, call, edit, fixture, ids
from studio_phase60_stop_and_respond_smoke import chain, run_to_end, transform, wait_run
from studio_phase183_thread_title_smoke import thread


def check_reporting(base):
    encoded = json.dumps({"password": "fixture"})
    flow = chain("p234-report", [{"id": "result", "kind": "set", "fields": {
        "ticket_id": "AUTO-42", "count": 3, "payload_note": encoded,
    }}], schema=32)
    flow["run_reporting"] = {"manual_baseline_ms": 20_000, "metadata_paths": {
        "ticket": ["result", "ticket_id"], "count": ["result", "count"],
        "skip": ["result", "missing"], "payload": ["result", "payload_note"],
    }}
    old = call(base, "/api/workflows", method="POST", status=201, payload={"workflow": flow})["revision"]
    flow["run_reporting"]["manual_baseline_ms"] = 40_000
    flow["nodes"][1]["fields"]["ticket_id"] = "CHAT-21"
    call(base, "/api/workflows", method="POST", status=201, payload={"workflow": flow, "expected_revision": old})
    result = call(base, "/api/runs", method="POST", status=202,
                  payload={"workflow_id": flow["id"], "revision": old, "input": {}})
    assert wait_run(base, result["run_id"])["state"] == "succeeded"
    captured = call(base, annotation(result["run_id"]))
    assert captured["metadata"] == {"count": "3", "ticket": "AUTO-42"}, captured
    assert captured["time_saved"]["manual_baseline_ms"] == 20_000, captured
    session = thread(base, mode="workflow", workflow_id=flow["id"], provider_id=None)
    turn = call(base, f"/api/chat/sessions/{session}/messages", method="POST", payload={"content": "Report the ticket."})
    actual = call(base, annotation(turn["assistant"]["run_id"]))
    assert actual["metadata"] == {"count": "3", "ticket": "CHAT-21"}, actual
    assert actual["time_saved"]["manual_baseline_ms"] == 40_000, actual

    failed = chain("p234-report-failure", [flow["nodes"][1],
        transform("stop", operation="stop_error", template="test stop")], schema=32)
    failed["run_reporting"] = flow["run_reporting"]
    call(base, "/api/workflows", method="POST", status=201, payload={"workflow": failed})
    stopped = run_to_end(base, failed["id"], {})
    assert stopped["state"] == "dead_letter", stopped
    report = call(base, annotation(stopped["id"]))
    assert report["metadata"] == {"count": "3", "ticket": "CHAT-21"}, report
    assert report["time_saved"]["saved_ms"] is None, report

    flow["id"] = "p234-illegal-report"
    flow["run_reporting"]["metadata_paths"] = {"leak": ["result", "password"]}
    call(base, "/api/workflows", method="POST", status=400, payload={"workflow": flow})
    return result["run_id"], captured


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--browser", action="store_true")
    args = parser.parse_args()
    with TemporaryDirectory() as folder:
        path = Path(folder) / "metadata.sqlite"
        with launch(test_binary(), path) as base:
            first, second, session, assistant = fixture(base)
            if args.browser:
                config = {"base": base, "first": first, "second": second, "thread": session, "assistant": assistant}
                script = Path(__file__).parent / "e2e" / "phase234_run_metadata.cjs"
                subprocess.run(["node", str(script)], check=True, timeout=100,
                               env={**os.environ, "REDDINGTON_PHASE234": json.dumps(config)})
            before = call(base, f"/api/runs/{first}")
            annotation_first = edit(base, first, {"metadata": {"ticket": " A-17 ", "desk": "all"},
                                                  "manual_baseline_ms": 10_000, "tags": ["manual"]})
            actual = before["finished_ms"] - before["created_ms"]
            assert annotation_first["metadata"] == {"ticket": "A-17", "desk": "all"}, annotation_first
            assert annotation_first["time_saved"] == {"manual_baseline_ms": 10_000,
                                                       "actual_ms": actual, "saved_ms": max(0, 10_000 - actual)}, annotation_first
            assert ids(base, "metadata_key=ticket&metadata_value=A-17&tag=manual") == [first]
            assert ids(base, "metadata_key=desk&metadata_value=all") == [first]
            assert ids(base, "metadata_key=ticket&metadata_value=missing") == []
            assert first in ids(base, "metadata_key=ticket")
            assert call(base, "/api/runs/history?metadata_key=desk")[0]["annotation"] == annotation_first
            edit(base, first, {"metadata": {"password": "sample"}, "tags": ["changed"]}, status=400)
            edit(base, first, {"metadata": {"payload": json.dumps({"password": "fixture"})},
                               "tags": ["changed"]}, status=400)
            edit(base, first, {"manual_baseline_ms": -1}, status=400)
            call(base, "/api/runs/history?metadata_value=A-17", status=400)
            assert call(base, annotation(first)) == annotation_first
            automated_id, automated = check_reporting(base)
        with launch(test_binary(), path) as base:
            assert call(base, annotation(first)) == annotation_first
            assert ids(base, "metadata_key=desk&metadata_value=all") == [first]
            assert call(base, annotation(automated_id)) == automated
            cleared = edit(base, first, {"metadata": {}, "manual_baseline_ms": 0})
            assert cleared == {**EMPTY, "tags": ["manual"]}, cleared
            assert ids(base, "metadata_key=desk") == []
    print(json.dumps({"studio_phase234_run_metadata": "passed", "browser": args.browser}))


if __name__ == "__main__":
    main()
