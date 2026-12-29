"""Phase 186: the last message of a chat thread taken back, or asked again.

Through the real server, with a scripted model that says what it was sent.
With --browser, the buttons on the message.
"""
import json
import os
import sqlite3
import subprocess
import sys
import threading
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, publish
from studio_phase183_thread_title_smoke import asked_for, model, provider, thread

CHECKS = 0


def check(condition, detail=""):
    global CHECKS
    CHECKS += 1
    assert condition, detail


def say(base, scripted, one, content, reply, **more):
    scripted.reply = reply
    return call(base, f"/api/chat/sessions/{one}/messages", method="POST", payload={"content": content, **more})


def undo(base, one, message_id, status=200, scope=""):
    return call(base, f"/api/chat/sessions/{one}/undo{scope}", method="POST", payload={"message_id": message_id}, status=status)


def said(base, one):
    return [(item["role"], item["content"]) for item in call(base, f"/api/chat/sessions/{one}")["messages"]]


def the_last_exchange_goes(base, scripted):
    one = thread(base)
    first = say(base, scripted, one, "First p186", "One.")["user"]
    second = say(base, scripted, one, "Second p186", "Two.", attachments=[{"name": "note.txt"}])
    answer = second["assistant"]
    # Only the last message of the person, by its own id.
    for other in (first["id"], answer["id"], "cmsg-0000000000000000", ""):
        check("last message of yours" in undo(base, one, other, 409)["message"], other)
    check(len(said(base, one)) == 4)
    gone = undo(base, one, second["user"]["id"])
    check(gone["undone"] == second["user"], gone)
    check([item["content"] for item in gone["messages"]] == ["First p186", "One."], gone)
    check(gone["session"]["id"] == one and gone["session"]["title"] == "First p186", gone["session"])
    # Twice the same request takes back nothing more.
    undo(base, one, second["user"]["id"], 409)
    # What was taken back is not told to the model again.
    scripted.asked.clear()
    say(base, scripted, one, "Third p186", "Three.")
    sent = json.dumps(scripted.asked)
    check("First p186" in sent and "Third p186" in sent and "Second p186" not in sent and "Two." not in sent, sent)
    # Down to an empty thread, and not past it.
    undo(base, one, call(base, f"/api/chat/sessions/{one}")["messages"][2]["id"])
    undo(base, one, first["id"])
    check(said(base, one) == [])
    undo(base, one, first["id"], 409)
    return one


def another_thread_is_left_alone(base, scripted):
    one, other = thread(base), thread(base)
    mine = say(base, scripted, one, "Mine p186", "Yes.")["user"]
    theirs = say(base, scripted, other, "Theirs p186", "No.")["user"]
    undo(base, one, theirs["id"], 409)
    fork = call(base, f"/api/chat/sessions/{one}/fork", method="POST", status=201, payload={"from_message_id": mine["id"]})
    undo(base, one, mine["id"])
    check(said(base, one) == [] and len(said(base, other)) == 2)
    # A thread forked from it has its own copy.
    check(said(base, fork["id"]) == [("user", "Mine p186")])
    call(base, "/api/chat/sessions/chat-0000000000000000/undo", method="POST", payload={"message_id": mine["id"]}, status=404)
    check(len(said(base, other)) == 2)


def not_while_it_is_answered(base, scripted):
    """The answer would be left in the thread with nothing before it."""
    one = thread(base)
    first = say(base, scripted, one, "First p186", "One.")["user"]
    scripted.asked.clear()
    scripted.gate = threading.Event()
    with ThreadPoolExecutor(max_workers=1) as pool:
        asking = pool.submit(say, base, scripted, one, "Slow p186", "At last.")
        asked_for(scripted)
        waiting = call(base, f"/api/chat/sessions/{one}")["messages"][-1]
        check(waiting["content"] == "Slow p186", waiting)
        for message_id in (waiting["id"], first["id"]):
            check("under way" in undo(base, one, message_id, 409)["message"])
        scripted.gate.set()
        asking.result()
    scripted.gate = None
    check(said(base, one)[-2:] == [("user", "Slow p186"), ("assistant", "At last.")])
    undo(base, one, waiting["id"])
    check(len(said(base, one)) == 2)
    # A model that failed: the server's notice goes with the message.
    scripted.status = 500
    failed = say(base, scripted, one, "Fails p186", "")["user"]
    scripted.status = 200
    undo(base, one, failed["id"])
    check(len(said(base, one)) == 2)


def a_run_stays_recorded(base, scripted):
    publish(base, chain("p186-flow", [{"id": "later", "kind": "wait", "wait_ms": 1}]))
    one = thread(base, mode="workflow", workflow_id="p186-flow")
    turn = say(base, scripted, one, "Run it p186", "")
    run = turn["assistant"]["run_id"]
    check(run, turn["assistant"])
    undo(base, one, turn["user"]["id"])
    check(said(base, one) == [])
    check(call(base, f"/api/runs/{run}")["id"] == run)


def not_what_a_harness_was_told(base, scripted, path):
    call(base, "/api/model-providers", method="POST", status=201, payload={
        "id": "p186-harness", "name": "Harness", "kind": "acp", "classification": "standard",
        "locality": "local", "model_id": "model", "enabled": True})
    one = thread(base)
    turn = say(base, scripted, one, "Told p186", "Yes.")
    call(base, f"/api/chat/sessions/{one}", method="PATCH", payload={"provider_id": "p186-harness"})
    check("harness remembers" in undo(base, one, turn["user"]["id"], 409)["message"])
    call(base, f"/api/chat/sessions/{one}", method="PATCH", payload={"provider_id": "p183"})
    # A thread that had a harness and has a model now: that turn stays.
    def receipt(statement, *values):
        with sqlite3.connect(path, timeout=20) as db:
            db.execute("PRAGMA foreign_keys=ON")
            db.execute(statement, values)
    receipt("INSERT INTO chat_harness_turns(user_message_id,session_id,provider_id,state,started_ms,finished_ms) "
            "VALUES(?,?,'p186-harness','completed',1,2)", turn["user"]["id"], one)
    check("a harness was told" in undo(base, one, turn["user"]["id"], 409)["message"])
    check(len(said(base, one)) == 2)
    # What a model answered after it may go.
    later = say(base, scripted, one, "Later p186", "Sure.")["user"]
    undo(base, one, later["id"])
    check(len(said(base, one)) == 2)
    receipt("DELETE FROM chat_harness_turns WHERE session_id=?", one)
    undo(base, one, turn["user"]["id"])
    check(said(base, one) == [])


def in_the_browser(base, scripted):
    """Run with --browser."""
    one = thread(base)
    say(base, scripted, one, "First p186", "One.")
    say(base, scripted, one, "Second p186", "Two.")
    call(base, "/api/model-providers", method="POST", status=201, payload={
        "id": "p186-harness", "name": "Harness", "kind": "acp", "classification": "standard",
        "locality": "local", "model_id": "model", "enabled": True})
    harness = thread(base)
    say(base, scripted, harness, "Told p186", "Yes.")
    call(base, f"/api/chat/sessions/{harness}", method="PATCH", payload={"provider_id": "p186-harness"})
    scripted.reply = "Another answer."
    scripted.asked.clear()
    subprocess.run(["node", str(Path(__file__).resolve().parent / "e2e" / "phase186_undo_last.cjs")], check=True, timeout=90,
                   env={**os.environ, "REDDINGTON_UNDO": json.dumps({"base": base, "thread": one, "harness": harness})})
    check(said(base, one) == [("user", "First p186"), ("assistant", "One."),
                              ("user", "Second p186, changed"), ("assistant", "Another answer.")], said(base, one))
    # The fork made from the first answer, by the button.
    forks = [item for item in call(base, "/api/chat/sessions")["sessions"] if item.get("parent_session_id") == one]
    check(len(forks) == 1 and said(base, forks[0]["id"]) == [("user", "First p186"), ("assistant", "One.")], forks)
    # Asked again once, then once with the changed text: the first answer was in neither.
    check(len(scripted.asked) == 2 and "Two." not in json.dumps(scripted.asked), scripted.asked)


def while_answers_are_late(base, scripted, path):
    """Run with --browser: answers held back or lost, and the person elsewhere meanwhile."""
    # A newly created thread must choose the fixture. The installed default
    # has no server in this test and its startup can take longer than the test.
    builtin = next(item for item in call(base, "/api/model-providers") if item["builtin"])
    fields = ("name", "kind", "classification", "locality", "model_id")
    call(base, f"/api/model-providers/{builtin['id']}", method="PUT", payload={
        **{key: builtin[key] for key in fields}, "expected_revision": builtin["revision"],
        "enabled": False,
    })
    for name in ("p186-elsewhere", "p186-empty", "p186-empty2"):
        call(base, "/api/workspaces", method="POST", status=201, payload={"id": name, "name": name})
    def started(content, **draft):
        one = thread(base, **draft)
        say(base, scripted, one, content, "Yes.")
        return one
    publish(base, chain("p186-again", [{"id": "later", "kind": "wait", "wait_ms": 1}]))
    config = {
        "base": base, "workspace": "p186-elsewhere", "empty": "p186-empty", "empty2": "p186-empty2",
        "elsewhere": started("Elsewhere p186", workspace_id="p186-elsewhere"), "other": started("Other p186"),
        "threads": {name: started(content) for name, content in (
            ("undo", "Undo p186"), ("typed", "Typed p186"), ("again", "Again p186"), ("moved", "Moved p186"),
            ("between", "Between p186"),
            ("lostUndo", "Lost undo p186"), ("lostSend", "Lost send p186"), ("cut", "Cut p186"))}}
    config["threads"]["flow"] = started("Flow p186", mode="workflow", workflow_id="p186-again")

    def runs():
        with sqlite3.connect(path, timeout=20) as db:
            return db.execute("SELECT count(*) FROM runs WHERE workflow_id='p186-again'").fetchone()[0]
    check(runs() == 1, runs())
    scripted.reply = "Again."
    scripted.asked.clear()
    subprocess.run(["node", str(Path(__file__).resolve().parent / "e2e" / "phase186_undo_delayed.cjs")], check=True, timeout=90,
                   env={**os.environ, "REDDINGTON_UNDO_DELAYED": json.dumps(config)})
    # Said yes to once, with its answer lost: one more run, not two.
    check(runs() == 2, runs())
    # The one resend and the first message of each deliberately delayed thread.
    check([request["messages"][-1]["content"] for request in scripted.asked]
          == ["user: Lost send p186", "user: New p186", "user: Newer p186"], scripted.asked)


def main():
    with TemporaryDirectory() as folder, model() as (scripted, url):
        path = Path(folder) / "phase186.sqlite"
        with launch(test_binary(), path) as base:
            provider(base, "p183", url)
            if "--browser" in sys.argv:
                in_the_browser(base, scripted)
                while_answers_are_late(base, scripted, path)
                print(json.dumps({"studio_phase186_undo_last_browser": "passed"}))
                return
            the_last_exchange_goes(base, scripted)
            another_thread_is_left_alone(base, scripted)
            not_while_it_is_answered(base, scripted)
            a_run_stays_recorded(base, scripted)
            not_what_a_harness_was_told(base, scripted, path)
    print(json.dumps({"studio_phase186_undo_last": "passed", "checks": CHECKS}))


if __name__ == "__main__":
    sys.exit(main())
