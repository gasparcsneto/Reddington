"""Phase 189: an earlier message of a chat thread, edited.

Through the real server, with a scripted model that says what it was sent.
With --browser, the button on the message.
"""
import json
import os
import sqlite3
import subprocess
import sys
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call
from studio_phase183_thread_title_smoke import model, provider, thread
from studio_phase186_undo_last_smoke import said, say

CHECKS = 0


def check(condition, detail=""):
    global CHECKS
    CHECKS += 1
    assert condition, detail


def edit(base, one, message_id, through, status=200):
    return call(base, f"/api/chat/sessions/{one}/undo", method="POST", status=status,
                payload={"message_id": message_id, "through": through})


def talked(base, scripted):
    one = thread(base)
    for content, reply in (("First p189", "One."), ("Second p189", "Two."), ("Third p189", "Three.")):
        say(base, scripted, one, content, reply)
    return one, [item["id"] for item in call(base, f"/api/chat/sessions/{one}")["messages"]]


def an_earlier_message_goes_with_all_after_it(base, scripted):
    one, ids = talked(base, scripted)
    other, others = talked(base, scripted)
    # As it was in Phase 186 without `through`.
    refused = call(base, f"/api/chat/sessions/{one}/undo", method="POST", payload={"message_id": ids[2]}, status=409)
    check("last message of yours" in refused["message"], refused)
    # The end of the thread must be the one that was seen.
    for through in (ids[4], ids[2], others[5], "", "cmsg-0000000000000000"):
        check("gone on since" in edit(base, one, ids[2], through, 409)["message"], through)
    # An answer, another thread's message, or none.
    for message_id in (ids[1], ids[5], others[2], ""):
        check("not a message of yours" in edit(base, one, message_id, ids[5], 409)["message"], message_id)
    check(len(said(base, one)) == 6)
    gone = edit(base, one, ids[2], ids[5])
    check(gone["undone"]["id"] == ids[2] and gone["undone"]["content"] == "Second p189", gone["undone"])
    check([item["id"] for item in gone["messages"]] == ids[:2], gone["messages"])
    check(len(said(base, other)) == 6)
    # Sent changed, the model is told nothing of what went.
    scripted.asked.clear()
    say(base, scripted, one, "Second p189, changed", "Two again.")
    sent = json.dumps(scripted.asked)
    check("First p189" in sent and "Second p189, changed" in sent and "Two." not in sent and "Third p189" not in sent, sent)
    # The last one, and the first one, may be named the same way.
    ids = [item["id"] for item in call(base, f"/api/chat/sessions/{one}")["messages"]]
    edit(base, one, ids[2], ids[3])
    edit(base, one, ids[0], ids[1])
    check(said(base, one) == [])
    edit(base, one, ids[0], ids[1], 409)


def nothing_goes_when_a_harness_was_told_part_of_it(base, scripted, path):
    one, ids = talked(base, scripted)
    with sqlite3.connect(path, timeout=20) as db:
        db.execute("PRAGMA foreign_keys=ON")
        db.execute("INSERT INTO chat_harness_turns(user_message_id,session_id,provider_id,state,started_ms,finished_ms) "
                   "VALUES(?,?,'p189-harness','completed',1,2)", (ids[2], one))
    check("a harness was told" in edit(base, one, ids[0], ids[5], 409)["message"])
    check(len(said(base, one)) == 6)
    # What came after it may go.
    edit(base, one, ids[4], ids[5])
    check(len(said(base, one)) == 4)


def in_the_browser(base, scripted):
    one, ids = talked(base, scripted)
    other = thread(base)
    say(base, scripted, other, "Other p189", "Yes.")
    scripted.reply = "Another answer."
    scripted.asked.clear()
    subprocess.run(["node", str(Path(__file__).resolve().parent / "e2e" / "phase189_edit_message.cjs")], check=True, timeout=90,
                   env={**os.environ, "REDDINGTON_EDIT": json.dumps({"base": base, "thread": one, "second": ids[2], "other": other})})
    check(len(scripted.asked) == 1 and "Second p189, changed" in json.dumps(scripted.asked), scripted.asked)
    check(said(base, one) == [] and len(said(base, other)) == 2, said(base, one))


def main():
    with TemporaryDirectory() as folder, model() as (scripted, url):
        path = Path(folder) / "phase189.sqlite"
        with launch(test_binary(), path) as base:
            provider(base, "p183", url)
            if "--browser" in sys.argv:
                in_the_browser(base, scripted)
                print(json.dumps({"studio_phase189_edit_message_browser": "passed"}))
                return
            an_earlier_message_goes_with_all_after_it(base, scripted)
            nothing_goes_when_a_harness_was_told_part_of_it(base, scripted, path)
    print(json.dumps({"studio_phase189_edit_message": "passed", "checks": CHECKS}))


if __name__ == "__main__":
    sys.exit(main())
