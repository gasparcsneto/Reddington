"""Run the same small code state through live webhooks, previews and workflow Chat."""
import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, hook, publish, run_to_end, step, transform, wait_run, webhook
from studio_phase157_one_shot_schedule_smoke import shown, tick
from studio_phase183_thread_title_smoke import thread


SCRIPT = """shared = static_data['workflow']
local = static_data['node']
shared['count'] = shared.get('count', 0) + 1
local['count'] = local.get('count', 0) + 1
result = {'shared': shared['count'], 'local': local['count']}
"""


def workflow(name, *, fail=False, enabled=True):
    nodes = [{"id": node, "kind": "code", "code": {"script": SCRIPT, "static_data": enabled}}
             for node in ("first", "second")]
    if fail:
        nodes.append(transform("stop", operation="stop_error", template="Fixture failure after both staged writes"))
    return chain(name, nodes, schema=32, trigger=webhook(name))


def expect(run, first, second, local, state="succeeded"):
    assert run["state"] == state, run
    for node, shared in (("first", first), ("second", second)):
        assert step(run, node)["output"]["result"] == {"shared": shared, "local": local}, run


def fire(base, path):
    response = hook(base, path, {})
    return wait_run(base, json.loads(response["body"])["run_id"])


def main():
    with TemporaryDirectory() as folder:
        binary = test_binary()
        database = Path(folder) / "static-data.sqlite"
        with launch(binary, database) as base:
            if "--browser" in sys.argv:
                original = workflow("static-data", enabled=False)
                original["nodes"] = original["nodes"][:2]
                original["edges"] = original["edges"][:1]
                publish(base, original)
                script = Path(__file__).parent / "e2e" / "phase205_workflow_static_data.cjs"
                subprocess.run(["node", str(script)], check=True, timeout=95,
                               env={**os.environ, "REDDINGTON_PHASE205_BASE": base})
                for count in (1, 2):
                    run = fire(base, "static-data")
                    assert step(run, "first")["output"]["result"] == {"shared": count, "local": count}
                print(json.dumps({"studio_phase205_static_data_browser": "passed"}))
                return
            registration = publish(base, workflow("static-data"))
            published = fire(base, "static-data")
            expect(published, 1, 2, 1)
            test = call(base, f"/api/triggers/{registration['id']}/test", method="POST", payload={})
            expect(wait_run(base, test["run_id"]), 1, 1, 1)
            expect(run_to_end(base, "static-data", {}), 1, 1, 1)
            replay = call(base, f"/api/runs/{published['id']}/replay", method="POST", status=202)
            expect(wait_run(base, replay["run_id"]), 1, 1, 1)

            session = thread(base, mode="workflow", workflow_id="static-data", provider_id=None)
            result = call(base, f"/api/chat/sessions/{session}/messages", method="POST",
                          payload={"content": "Run the workflow in this conversation."})
            expect(wait_run(base, result["assistant"]["run_id"]), 1, 1, 1)
            publish(base, workflow("static-failure", fail=True))
            for _ in range(2):
                expect(fire(base, "static-failure"), 1, 2, 1, "dead_letter")
            schedule = workflow("static-schedule")
            schedule["nodes"][0]["trigger"] = {"trigger_type": "schedule", "schedule": "@every 15m"}
            schedule = publish(base, schedule)
            for count in (1, 2):
                fires = tick(base, shown(base, schedule)["next_run_at"])["fired"]
                assert len(fires) == 1, fires
                expect(wait_run(base, fires[0]["run_id"]), 2 * count - 1, 2 * count, count)
        with launch(binary, database) as base:
            expect(fire(base, "static-data"), 3, 4, 2)
    print(json.dumps({"studio_phase205_static_data": "passed"}))


if __name__ == "__main__":
    main()
