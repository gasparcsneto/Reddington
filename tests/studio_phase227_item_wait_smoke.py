"""Keep item lineage and node settings across a durable wait."""

import argparse
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import step
from studio_phase175_wait_resume_smoke import after, call, ended, pause, resume, save, sleeping, start
from studio_phase183_thread_title_smoke import thread
from studio_phase207_item_settings_smoke import item_graph


DATA = {"items": [{"order": 1}, {"order": 2}]}


def signal_wait(**settings):
    return {"id": "pause", "kind": "wait", "wait_for_signal": True, **settings}


def links(node, count):
    return [[{"node": node, "port": "main", "index": index}] for index in range(count)]


def pinned_revision_and_restart(database):
    binary = test_binary()
    key = "item-wait-pinned"
    with launch(binary, database) as base:
        save(base, item_graph(key, [signal_wait(), after()]))
        original = start(base, key, DATA)
        view = sleeping(base, original)
        save(base, item_graph(key, [signal_wait(execute_once=True), after()]), expected_revision=view["revision"])
    with launch(binary, database) as base:
        waiting = sleeping(base, original)
        assert "wake_ms" not in step(waiting, "pause")
        status, _ = resume(base, original, payload={"marker": "z" * 40_000})
        assert status == 400 and sleeping(base, original)["revision"] == view["revision"]
        assert resume(base, original, payload={"next": "approved"})[0] == 200
        complete = ended(base, original)
        assert complete["state"] == "succeeded" and complete["revision"] == view["revision"]
        waited = step(complete, "pause")["output"]["items"]
        assert [item["json"]["order"] for item in waited] == [1, 2]
        assert [item["json"]["resumed"]["body"] for item in waited] == [{"next": "approved"}] * 2
        assert [item["paired"] for item in waited] == links("start", 2)
        assert [item["paired"] for item in complete["output"]["after"]["items"]] == links("pause", 2)
        assert resume(base, original)[0] == 409


def timed_and_empty(base):
    wait = pause(wait_ms=250)
    wait["execute_once"] = True
    save(base, item_graph("item-wait-timed", [wait, after()]))
    timed = ended(base, start(base, "item-wait-timed", DATA))
    assert timed["state"] == "succeeded", timed
    item, = step(timed, "pause")["output"]["items"]
    assert item["json"]["order"] == 1 and "resumed" not in item["json"]
    assert item["paired"] == links("start", 1)[0]

    save(base, item_graph("item-wait-empty", [signal_wait(always_output_data=True), after()]))
    run = start(base, "item-wait-empty", {"items": []})
    sleeping(base, run)
    assert resume(base, run, payload={"note": "continue"})[0] == 200
    item, = step(ended(base, run), "pause")["output"]["items"]
    assert item["paired"] == []
    assert set(item["json"]) == {"resumed"}
    assert item["json"]["resumed"]["body"] == {"note": "continue"}


def browser_and_chat(base, browser):
    key = "item-wait-studio"
    workflow = item_graph(key, [pause(), after()])
    for index, node in enumerate(workflow["nodes"]):
        node["position"] = {"x": 95 + 310 * index, "y": 175}
    save(base, workflow)
    if browser:
        script = Path(__file__).parent / "e2e" / "phase226_signal_wait.cjs"
        subprocess.run(["node", str(script)], check=True, timeout=100,
                       env={**os.environ, "REDDINGTON_PHASE226_BASE": base})
    chat_key = "item-wait-chat"
    save(base, item_graph(chat_key, [signal_wait(), after()]))
    session = thread(base, mode="workflow", workflow_id=chat_key, provider_id=None)
    response = call(base, f"/api/chat/sessions/{session}/messages", method="POST",
                    payload={"content": "Wait for an editor."})["assistant"]
    assert "waiting for an editor to resume it" in response["content"]
    assert resume(base, response["run_id"], payload={"marker": 7})[0] == 200
    chat = ended(base, response["run_id"])
    item, = step(chat, "pause")["output"]["items"]
    assert item["json"]["resumed"]["body"] == {"marker": 7}
    assert item["paired"] == links("start", 1)[0]


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--browser", action="store_true")
    args = parser.parse_args()
    with TemporaryDirectory() as folder:
        root = Path(folder)
        pinned_revision_and_restart(root / "pinned.sqlite")
        with launch(test_binary(), root / "studio.sqlite") as base:
            browser_and_chat(base, args.browser)
            timed_and_empty(base)
    print(json.dumps({"studio_phase227_item_wait": "passed", "browser": args.browser}))


if __name__ == "__main__":
    main()
