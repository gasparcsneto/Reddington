"""Several runs replayed by one call.

`POST /api/runs/replay` with `{"run_ids": [...]}` replays each named run as
`POST /api/runs/{id}/replay` does: a new run with the same input and
revision. Checked here, through the real server: each run is replayed on
its own, in the order asked; one that cannot be replayed (not there, still
open, past its keep time, no room in the queue) is told with its reason and
does not stop the others; a call that is refused replays nothing; and with
members, only an editor's sign-in replays. The "Replay failed runs shown"
button of the run history is drawn by the browser and is not exercised
here.
"""
import os
import sqlite3
import sys
import time
from contextlib import closing
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase107_api_keys_smoke import cli
from studio_phase175_wait_resume_smoke import after, call, ended, pause, save, send, sleeping, start
from studio_phase60_stop_and_respond_smoke import chain, transform

CHECKS = 0
REPLAY = "/api/runs/replay"
DAY_MS = 86_400_000
MOST = 50


def check(condition, detail=None):
    global CHECKS
    assert condition, detail
    CHECKS += 1


def stops(workflow_id):
    """A workflow whose every run fails."""
    return chain(workflow_id, [transform("stop", operation="stop_error", template="stopped")])


def says(workflow_id):
    return chain(workflow_id, [transform("say", operation="template", template='{"said":"{{input.n}}"}')])


def failed(base, workflow_id, given, token=None):
    run = ended(base, start(base, workflow_id, given, token=token), token=token)
    assert run["state"] == "dead_letter", run
    return run["id"]


def replay(base, runs, **more):
    return send(base, REPLAY, method="POST", payload={"run_ids": runs}, **more)


def run_count(database):
    with closing(sqlite3.connect(database)) as connection:
        return connection.execute("SELECT COUNT(*) FROM runs").fetchone()[0]


def several_runs_are_replayed_by_one_call(base, database):
    save(base, stops("p176-stops"))
    save(base, says("p176-says"))
    first, second, third = (failed(base, "p176-stops", {"n": n}) for n in (1, 2, 3))
    fine = ended(base, start(base, "p176-says", {"n": 7}))
    check(fine["state"] == "succeeded", fine)
    before = run_count(database)

    # Asked in an order that is not the order they ran in.
    asked = [third, fine["id"], first]
    status, told = replay(base, asked)
    check(status == 200 and set(told) == {"replayed", "refused"} and told["refused"] == [], (status, told))
    check([item["run_id"] for item in told["replayed"]] == asked, told)
    check(all(set(item) == {"run_id", "new_run_id", "revision"} for item in told["replayed"]), told)
    new = [item["new_run_id"] for item in told["replayed"]]
    check(len(set(new)) == 3 and min(new) > max(first, second, third, fine["id"]), told)
    check(new == sorted(new), new)  # queued in the order asked
    check(run_count(database) == before + 3, (before, run_count(database)))
    for item, given, state in zip(told["replayed"], ({"n": 3}, {"n": 7}, {"n": 1}), ("dead_letter", "succeeded", "dead_letter")):
        again = ended(base, item["new_run_id"])
        source = call(base, f"/api/runs/{item['run_id']}")
        check(again["replay_of"] == item["run_id"], again)
        check(again["input"] == given == source["input"], (again["input"], source["input"]))
        check(again["revision"] == item["revision"] == source["revision"] == 1, (again, item))
        check(again["state"] == state == source["state"], (again["state"], state))
        check(again["workflow_id"] == source["workflow_id"], again)
    said = next(step for step in ended(base, new[1])["steps"] if step["node_id"] == "say")
    check(said["output"]["said"] == "7", said)
    # The run that was not named was left alone.
    check(not any(item["run_id"] == second for item in told["replayed"]), told)

    # A run is replayed with the revision it ran with, though the workflow has a newer one that would not fail.
    call(base, "/api/workflows", method="POST", status=201, payload={"workflow": says("p176-stops"), "expected_revision": 1})
    status, told = replay(base, [second])
    check(status == 200 and told["replayed"][0]["revision"] == 1, told)
    again = ended(base, told["replayed"][0]["new_run_id"])
    check((again["state"], again["revision"], again["input"]) == ("dead_letter", 1, {"n": 2}), again)
    # One run alone, and a replay of a replay.
    status, told = replay(base, [new[0]])
    check(status == 200 and len(told["replayed"]) == 1 and told["refused"] == [], told)
    check(ended(base, told["replayed"][0]["new_run_id"])["replay_of"] == new[0], told)
    # Asked twice, a run is replayed twice: nothing remembers the first call.
    one, two = replay(base, [first])[1], replay(base, [first])[1]
    check(one["replayed"][0]["new_run_id"] != two["replayed"][0]["new_run_id"], (one, two))
    return first, second, third


def a_run_that_cannot_be_replayed_does_not_stop_the_others(base, database, runs):
    first, second, third = runs
    save(base, chain("p176-waits", [pause(), after()]))
    waiting = start(base, "p176-waits", {"n": 9})
    sleeping(base, waiting)
    queued_before = run_count(database)

    status, told = replay(base, [first, 987654, waiting, second, 987655, third])
    check(status == 200, (status, told))
    check([item["run_id"] for item in told["replayed"]] == [first, second, third], told)
    check([(item["run_id"], item["error"]) for item in told["refused"]] == [(987654, "not_found"), (waiting, "conflict"), (987655, "not_found")], told)
    check(all(set(item) == {"run_id", "error", "message"} for item in told["refused"]), told)
    check(told["refused"][0]["message"] == "Resource not found", told["refused"][0])
    check(told["refused"][1]["message"] == "finish or cancel the source run before replay", told["refused"][1])
    check(run_count(database) == queued_before + 3, (queued_before, run_count(database)))
    # The open run was not touched: it still waits, and no run replays it.
    check(sleeping(base, waiting)["state"] == "running")
    with closing(sqlite3.connect(database)) as connection:
        check(connection.execute("SELECT COUNT(*) FROM runs WHERE replay_of=?1", (waiting,)).fetchone()[0] == 0)

    # Only runs that cannot be replayed: the call is answered, and replays none.
    status, told = replay(base, [waiting, 987654])
    check(status == 200 and told["replayed"] == [] and [item["error"] for item in told["refused"]] == ["conflict", "not_found"], told)
    check(run_count(database) == queued_before + 3)

    # Once it is cancelled, the same run is replayed, and its replay waits as it did.
    call(base, f"/api/runs/{waiting}/cancel", method="POST", payload={})
    status, told = replay(base, [waiting])
    check(status == 200 and told["refused"] == [] and told["replayed"][0]["run_id"] == waiting, told)
    again = told["replayed"][0]["new_run_id"]
    check(sleeping(base, again)["input"] == {"n": 9})
    call(base, f"/api/runs/{again}/cancel", method="POST", payload={})


def a_call_that_is_refused_replays_nothing(base, database, runs):
    first, second, _ = runs
    before = run_count(database)
    said = "the body must be {\"run_ids\": [run numbers]}"
    for label, payload, message in [
        ("no field", {}, said),
        ("no run", {"run_ids": []}, f"run_ids takes from 1 to {MOST} runs"),
        ("one too many", {"run_ids": list(range(1, MOST + 2))}, f"run_ids takes from 1 to {MOST} runs"),
        ("a run twice", {"run_ids": [first, second, first]}, "run_ids names a run twice"),
        ("zero", {"run_ids": [first, 0]}, "run_ids takes run numbers"),
        ("below zero", {"run_ids": [-first]}, "run_ids takes run numbers"),
        ("text", {"run_ids": [str(first)]}, said),
        ("a fraction", {"run_ids": [first + 0.5]}, said),
        ("null", {"run_ids": [None]}, said),
        ("not a list", {"run_ids": first}, said),
        ("null for the list", {"run_ids": None}, said),
        ("another field", {"run_ids": [first], "workflow_id": "p176-stops"}, said),
        ("a list", [first], said),
        ("too large a number", {"run_ids": [2 ** 63]}, said),
    ]:
        status, body = send(base, REPLAY, method="POST", payload=payload)
        check(status == 400 and body == {"error": "invalid_input", "message": message}, (label, status, body))
    for label, raw in [("not JSON", b"run_ids=1"), ("nothing", b""), ("spaces", b"  "), ("cut short", b'{"run_ids": [1')]:
        status, body = send(base, REPLAY, method="POST", raw=raw)
        check(status == 400 and body == {"error": "invalid_input", "message": said}, (label, status, body))
    # A body past the limit is not read.
    status, _ = send(base, REPLAY, method="POST", raw=b'{"run_ids": [1]' + b" " * 20_000 + b"}")
    check(status == 413, status)
    # The address replays; it lists nothing and is not taken for a run's number.
    for method in ("GET", "DELETE", "PUT"):
        status, body = send(base, REPLAY, method=method)
        check(status == 405, (method, status, body))
    check(run_count(database) == before, (before, run_count(database)))

    # The most a call takes is taken: fifty numbers, none of them a run.
    status, told = replay(base, list(range(900_001, 900_001 + MOST)))
    check(status == 200 and told["replayed"] == [] and len(told["refused"]) == MOST, (status, told))
    check({item["error"] for item in told["refused"]} == {"not_found"}, told)
    check([item["run_id"] for item in told["refused"]] == list(range(900_001, 900_001 + MOST)), told)
    check(run_count(database) == before)
    # The content type does not decide: the body is read as JSON whatever it is called.
    status, told = send(base, REPLAY, method="POST", raw=b'  {"run_ids": [987654]}\n')
    check(status == 200 and told["refused"][0]["error"] == "not_found", (status, told))


def a_full_queue_refuses_the_runs_it_has_no_room_for(base, database, runs):
    first, second, third = runs
    # Fill the queue with runs that wait, then make room for exactly one.
    held = []
    while True:
        status, body = send(base, "/api/runs", method="POST", payload={"workflow_id": "p176-waits", "input": {}})
        if status == 429:
            break
        assert status == 202 and len(held) < 200, (status, body, len(held))
        held.append(body["run_id"])
    check(len(held) >= 100, len(held))
    call(base, f"/api/runs/{held.pop()}/cancel", method="POST", payload={})
    before = run_count(database)

    status, told = replay(base, [first, second, third])
    check(status == 200, (status, told))
    check([item["run_id"] for item in told["replayed"]] == [first], told)
    check([(item["run_id"], item["error"], item["message"]) for item in told["refused"]]
          == [(second, "capacity", "Execution queue is full"), (third, "capacity", "Execution queue is full")], told)
    check(run_count(database) == before + 1, (before, run_count(database)))
    ended(base, told["replayed"][0]["new_run_id"])
    for run_id in held:
        call(base, f"/api/runs/{run_id}/cancel", method="POST", payload={})
    # With room again, the two that were refused are replayed.
    status, told = replay(base, [second, third])
    check(status == 200 and told["refused"] == [] and len(told["replayed"]) == 2, told)
    for item in told["replayed"]:
        ended(base, item["new_run_id"])


def a_run_past_its_keep_time_is_refused_beside_one_that_is_not(binary, tmp):
    database = Path(tmp) / "kept.sqlite"
    names = ("REDDINGTON_RETAIN_RUN_DAYS", "REDDINGTON_JANITOR_SECS")
    previous = {name: os.environ.get(name) for name in names}
    try:
        with launch(binary, database) as base:
            save(base, stops("p176-old"))
            old = failed(base, "p176-old", {"n": 1})
            fresh = failed(base, "p176-old", {"n": 2})
        with closing(sqlite3.connect(database)) as connection, connection:
            connection.execute("UPDATE runs SET created_ms=?1, finished_ms=?1 WHERE id=?2", (int(time.time() * 1000) - 40 * DAY_MS, old))
        os.environ["REDDINGTON_RETAIN_RUN_DAYS"] = "30"
        os.environ["REDDINGTON_JANITOR_SECS"] = "1"
        with launch(binary, database) as base:
            began = time.monotonic()
            while "expired_ms" not in call(base, f"/api/runs/{old}"):
                assert time.monotonic() - began < 15, "the old run kept its content"
                time.sleep(0.1)
            status, told = replay(base, [old, fresh])
            check(status == 200, (status, told))
            check([item["run_id"] for item in told["replayed"]] == [fresh], told)
            [refused] = told["refused"]
            check((refused["run_id"], refused["error"]) == (old, "conflict"), refused)
            check("cannot be replayed" in refused["message"], refused)
            check(ended(base, told["replayed"][0]["new_run_id"])["input"] == {"n": 2})
            # The same reason as the replay of that one run gives.
            status, alone = send(base, f"/api/runs/{old}/replay", method="POST", payload={})
            check(status == 409 and alone["message"] == refused["message"], (alone, refused))
    finally:
        for name, value in previous.items():
            if value is None:
                os.environ.pop(name, None)
            else:
                os.environ[name] = value


def only_an_editor_replays(binary, tmp):
    auth = Path(tmp) / "members.json"
    database = Path(tmp) / "members.sqlite"
    previous = os.environ.get("REDDINGTON_AUTH_FILE")
    os.environ["REDDINGTON_AUTH_FILE"] = str(auth)
    try:
        cli(binary, "auth-entry", "olga", "owner", "--write")
        builder = cli(binary, "api-key", "builder", "editor", "--write")["token"]
        reader = cli(binary, "api-key", "reader", "viewer", "--write")["token"]
        with launch(binary, database) as base:
            save(base, stops("p176-members"), token=builder)
            run_id = failed(base, "p176-members", {"n": 1}, token=builder)
            before = run_count(database)
            for label, token, expected in [("no sign-in", None, 401), ("not a token", "not-a-token", 401), ("a viewer", reader, 403)]:
                status, body = replay(base, [run_id], token=token)
                check(status == expected, (label, status, body))
                # Refused before the body is looked at: a body that would be refused gets the same answer.
                status, body = replay(base, [], token=token)
                check(status == expected, (label, status, body))
            check(run_count(database) == before, (before, run_count(database)))
            status, told = replay(base, [run_id], token=builder)
            check(status == 200 and told["refused"] == [] and told["replayed"][0]["run_id"] == run_id, (status, told))
            check(ended(base, told["replayed"][0]["new_run_id"], token=reader)["replay_of"] == run_id)
            check(run_count(database) == before + 1)
    finally:
        if previous is None:
            os.environ.pop("REDDINGTON_AUTH_FILE", None)
        else:
            os.environ["REDDINGTON_AUTH_FILE"] = previous


def main():
    binary = test_binary()
    with TemporaryDirectory() as tmp:
        database = Path(tmp) / "replays.sqlite"
        with launch(binary, database) as base:
            runs = several_runs_are_replayed_by_one_call(base, database)
            a_run_that_cannot_be_replayed_does_not_stop_the_others(base, database, runs)
            a_call_that_is_refused_replays_nothing(base, database, runs)
            a_full_queue_refuses_the_runs_it_has_no_room_for(base, database, runs)
            # The replay of one run is what it was.
            status, alone = send(base, f"/api/runs/{runs[0]}/replay", method="POST", payload={})
            check(status == 202 and set(alone) == {"run_id", "revision", "reused"}, (status, alone))
            # The route is in the document the Studio serves of its own API.
            operation = call(base, "/api/openapi.json")["paths"][REPLAY]["post"]
            check(operation["operationId"] == "replayRuns" and set(operation["responses"]) == {"200", "400", "401", "403"}, operation)
        # No change to the database's layout.
        with closing(sqlite3.connect(database)) as connection:
            check(connection.execute("PRAGMA user_version").fetchone()[0] == 72)
        a_run_past_its_keep_time_is_refused_beside_one_that_is_not(binary, tmp)
        only_an_editor_replays(binary, tmp)
    print(f"phase 176 replay runs smoke passed ({CHECKS} checks)")


if __name__ == "__main__":
    sys.exit(main())
