"""Run pinned Wait versions across publication, replay, restart, Canvas and Chat."""

import argparse
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import chain, step
from studio_phase175_wait_resume_smoke import after, call, ended, pause, resume, save, sleeping, start
from studio_phase183_thread_title_smoke import thread


def timed():
    return {**pause(), "node_version": 1}


def signal():
    return {"id": "pause", "kind": "wait", "wait_for_signal": True, "node_version": 2}


def stored_wait(base, workflow, revision):
    stored = call(base, f"/api/workflows/{workflow}?revision={revision}")
    return next(node for node in stored["workflow"]["nodes"] if node["id"] == "pause")


def incompatible_versions(base):
    for node, version in (
        ({**timed(), "node_version": 0}, 32),
        ({**signal(), "node_version": 1}, 32),
        ({**timed(), "node_version": 3}, 32),
        (timed(), 31),
        ({**after("pause"), "node_version": 2}, 32),
    ):
        graph = chain("unsupported-node-version", [node, after()], schema=version)
        error = call(base, "/api/workflows", method="POST", status=400,
                     payload={"workflow": graph, "expected_revision": None})
        assert "version" in error["message"], error


def durable_revision(database):
    binary = test_binary()
    key = "versioned-wait"
    with launch(binary, database) as base:
        legacy = save(base, chain(key, [pause(), after()], schema=31))["revision"]
        assert "node_version" not in stored_wait(base, key, legacy)
        assert "wake_ms" in step(sleeping(base, start(base, key)), "pause")
        old = save(base, chain(key, [timed(), after()], schema=32), expected_revision=legacy)["revision"]
        run = start(base, key, {"counter": 4})
        deadline = step(sleeping(base, run), "pause")["wake_ms"]
        new = save(base, chain(key, [signal(), after()], schema=32), expected_revision=old)["revision"]

    with launch(binary, database) as base:
        assert "node_version" not in stored_wait(base, key, legacy)
        assert stored_wait(base, key, old)["node_version"] == 1
        assert stored_wait(base, key, new)["node_version"] == 2
        original = sleeping(base, run)
        assert original["revision"] == old and step(original, "pause")["wake_ms"] == deadline
        assert resume(base, run)[0] == 200
        assert ended(base, run)["output"]["after"]["counter"] == 4

        replay = call(base, f"/api/runs/{run}/replay", method="POST", status=202, payload={})["run_id"]
        replayed = sleeping(base, replay)
        assert replayed["revision"] == old and "wake_ms" in step(replayed, "pause"), replayed
        assert resume(base, replay)[0] == 200

        session = thread(base, mode="workflow", workflow_id=key, provider_id=None)
        note = call(base, f"/api/chat/sessions/{session}/messages", method="POST",
                    payload={"content": "Await an editor."})["assistant"]
        latest = sleeping(base, note["run_id"])
        assert latest["revision"] == new and "wake_ms" not in step(latest, "pause"), latest
        assert "waiting for an editor to resume it" in note["content"]
        assert resume(base, latest["id"])[0] == 200
        assert ended(base, latest["id"])["state"] == "succeeded"


def mixed_versions(base):
    key = "two-versions-in-one-workflow"
    save(base, chain(key, [{**timed(), "id": "timed"}, signal(), after()], schema=32))
    run = start(base, key)
    assert "wake_ms" in step(sleeping(base, run, node="timed"), "timed")
    assert resume(base, run, node="timed")[0] == 200
    assert "wake_ms" not in step(sleeping(base, run), "pause")
    assert resume(base, run)[0] == 200
    assert ended(base, run)["state"] == "succeeded"


def browser_check(base):
    graph = chain("wait-versions-in-studio", [timed(), after()], schema=32)
    for index, node in enumerate(graph["nodes"]):
        node["position"] = {"x": 100 + 320 * index, "y": 180}
    save(base, graph)
    script = Path(__file__).parent / "e2e" / "phase229_node_versions.cjs"
    subprocess.run(["node", str(script)], check=True, timeout=100,
                   env={**os.environ, "REDDINGTON_PHASE229_BASE": base})


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--browser", action="store_true")
    args = parser.parse_args()
    with TemporaryDirectory() as folder:
        root = Path(folder)
        durable_revision(root / "durable.sqlite")
        with launch(test_binary(), root / "studio.sqlite") as base:
            if args.browser:
                browser_check(base)
            incompatible_versions(base)
            mixed_versions(base)
    print(json.dumps({"studio_phase229_node_versions": "passed", "browser": args.browser}))


if __name__ == "__main__":
    main()
