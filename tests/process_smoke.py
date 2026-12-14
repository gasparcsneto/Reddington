"""Validate independent local worker processes using the same SQLite contract."""

from concurrent.futures import ThreadPoolExecutor
import json
import os
import subprocess
from pathlib import Path
import tempfile
import time
from urllib.request import Request, urlopen

from server_harness import launch, test_binary


def api(base, path, payload=None):
    body = json.dumps(payload).encode() if payload is not None else None
    request = Request(base + path, body, {"Content-Type": "application/json"})
    with urlopen(request, timeout=5) as response:
        return json.load(response)


def until_done(base, run_id):
    limit = time.monotonic() + 10
    while time.monotonic() < limit:
        run = api(base, f"/api/runs/{run_id}")
        if run["state"] == "succeeded":
            assert run["output"]["result"]["checked"] is True
            return api(base, f"/api/runs/{run_id}/events")
        assert run["state"] in {"queued", "running"}, run["state"]
        time.sleep(.03)
    raise AssertionError("run did not finish")


def main():
    binary = test_binary()
    with tempfile.TemporaryDirectory(prefix="reddington-process-") as directory:
        path = Path(directory) / "shared.sqlite"
        with launch(binary,path,worker_mode="external") as base:
            api(base,"/api/workflows",{"workflow":{
                "schema_version":1,"id":"independent","name":"Independent worker",
                "nodes":[{"id":"start","kind":"manual"},{"id":"result","kind":"set","fields":{"checked":True}}],
                "edges":[{"from":"start","to":"result"}],
            }})
            def submit():
                return api(base,"/api/runs",{"workflow_id":"independent","input":{"source":"local"}})["run_id"]
            run = submit()
            assert api(base,f"/api/runs/{run}")["state"]=="queued"
            with launch(binary,path,("worker",)) as first:
                events = until_done(base,run)
                assert {evt["worker"] for evt in events if evt["worker"]}=={first}
                with launch(binary,path,("worker",)) as second:
                    assert first != second
                    with ThreadPoolExecutor(max_workers=6) as callers:
                        work = list(callers.map(lambda _: submit(),range(18)))
                    owners=set()
                    for run_id in work:
                        events=until_done(base,run_id)
                        owners |= {evt["worker"] for evt in events if evt["worker"]}
                        assert sum(evt["kind"]=="step.succeeded" for evt in events)==2
                    assert owners <= {first,second} and owners
            offline=submit()
            assert api(base,f"/api/runs/{offline}")["state"]=="queued"
            with launch(binary,path,("worker",)) as restarted:
                assert restarted not in {first,second}
                assert {e["worker"] for e in until_done(base,offline) if e["worker"]}=={restarted}
            stats=api(base,"/api/status")
            assert stats["succeeded"]==20 and stats["queued"]==0,stats
            backup = Path(directory) / "verified.sqlite"
            environment = {**os.environ, "REDDINGTON_DB": str(path)}
            report = json.loads(subprocess.check_output(
                [str(binary), "backup", str(backup)], env=environment, timeout=10))
            assert report["runs"] == 20
            verified = json.loads(subprocess.check_output(
                [str(binary), "verify-backup", str(backup)], timeout=10))
            assert verified == report
    print("Process smoke passed: two independent workers, 20 durable runs, worker restart and verified SQLite backup.")


if __name__=="__main__":
    main()
