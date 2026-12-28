"""Trusted chat/run provenance is recorded for both chat admission paths."""
import json
import sqlite3
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.request import Request, urlopen

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, save, wait_run


def query(path, sql, args=()):
    with sqlite3.connect(path) as db:
        return db.execute(sql, args).fetchall()


def origins(path):
    return query(path, "SELECT run_id,session_id,user_message_id,workflow_id,workspace_id "
                 "FROM chat_run_origins ORDER BY run_id")


def stream_turn(base, link):
    request = Request(base + link + "/messages/stream",
                      json.dumps({"content": "Stream this workflow."}).encode(),
                      {"Content-Type": "application/json", "Accept": "text/event-stream"})
    events = {}
    with urlopen(request, timeout=60) as response:
        name = None
        for raw in response:
            line = raw.decode().rstrip("\n")
            if line.startswith("event:"):
                name = line[6:].strip()
            elif line.startswith("data:") and name:
                events[name] = json.loads(line[5:].strip())
                name = None
    assert "error" not in events, events.get("error")
    assert not events["done"]["cancelled"], events["done"]
    return events["start"]["user"]["id"], events["done"]["assistant"]["run_id"]


def main():
    with TemporaryDirectory() as folder:
        path = Path(folder) / "phase177.sqlite"
        with launch(test_binary(), path) as base:
            save(base, chain("p177-flow", [{"id": "answer", "kind": "set", "fields": {"done": True}}]))
            graph = call(base, "/api/runs", method="POST", status=202,
                         payload={"workflow_id": "p177-flow", "input": {}})["run_id"]
            assert wait_run(base, graph)["state"] == "succeeded"
            assert origins(path) == []
            thread = call(base, "/api/chat/sessions", method="POST", status=201,
                          payload={"mode": "workflow", "workflow_id": "p177-flow"})
            link = f"/api/chat/sessions/{thread['id']}"
            turn = call(base, link + "/messages", method="POST", payload={"content": "Run normally."})
            first = turn["assistant"]["run_id"]
            assert origins(path) == [(first, thread["id"], turn["user"]["id"], "p177-flow", "default")]
            user_id, second = stream_turn(base, link)
            assert wait_run(base, second)["state"] == "succeeded"
            assert origins(path)[1] == (second, thread["id"], user_id, "p177-flow", "default")
            before = origins(path)
            call(base, link + "/fork", method="POST", status=201,
                 payload={"from_message_id": turn["assistant"]["id"]})
            assert origins(path) == before
            counts = query(path, "SELECT COUNT(*) FROM runs")
            with sqlite3.connect(path) as db:
                db.execute("CREATE TRIGGER refuse_origin BEFORE INSERT ON chat_run_origins "
                           "BEGIN SELECT RAISE(ABORT,'fixture'); END")
            call(base, link + "/messages", method="POST", status=500,
                 payload={"content": "This admission must fail."})
            assert query(path, "SELECT COUNT(*) FROM runs") == counts
            assert origins(path) == before
            with sqlite3.connect(path) as db:
                db.execute("DROP TRIGGER refuse_origin")
            call(base, link, method="DELETE", status=204)
            assert origins(path) == []
            assert query(path, "SELECT COUNT(*) FROM runs") == counts
            assert query(path, "PRAGMA user_version") == [(73,)]
    print(json.dumps({"studio_phase177_chat_origin": "passed"}))


if __name__ == "__main__":
    main()
