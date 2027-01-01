"""A thread asks its own model for a name, through the real server: one call,
only when asked for, with the first message and its answer and nothing else;
what cannot be a name leaves the old one, and so does a rename made while the
model was answering."""
import json
import os
import socket
import sqlite3
import subprocess
import sys
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.parse import urlparse
from urllib.request import Request, urlopen

from server_harness import launch, test_binary
from studio_phase53_session_sandbox_smoke import flow
from studio_phase60_stop_and_respond_smoke import call, chain, save

CHECKS = 0


def check(condition, detail=None):
    global CHECKS
    CHECKS += 1
    assert condition, detail


class Model(BaseHTTPRequestHandler):
    """Answers with `reply` and keeps what it was sent; `gate` holds an answer back."""
    reply = ""
    status = 200
    asked = []
    gate = None
    patience = 20

    def log_message(self, format, *args):
        return

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers.get("Content-Length", "0"))) or b"{}")
        kind = type(self)
        kind.asked.append(request)
        if kind.gate:
            kind.gate.wait(kind.patience)
        body = json.dumps({"choices": [{"message": {"content": kind.reply}, "finish_reason": "stop"}]}).encode()
        self.send_response(kind.status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        try:
            self.end_headers()
            self.wfile.write(body)
        except (BrokenPipeError, ConnectionResetError):
            pass  # the caller gave up, as some checks have it do


@contextmanager
def model():
    kind = type("Scripted", (Model,), {"asked": []})
    server = ThreadingHTTPServer(("127.0.0.1", 0), kind)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        yield kind, f"http://127.0.0.1:{server.server_address[1]}/v1"
    finally:
        server.shutdown()
        server.server_close()


def provider(base, provider_id, base_url, **more):
    return call(base, "/api/model-providers", method="POST", status=201, payload={
        "id": provider_id, "name": provider_id, "kind": "openai_compatible",
        "classification": "standard", "locality": "local", "base_url": base_url, "model_id": "named-model",
        "api_key_env": None, "enabled": True, **more})


def thread(base, **draft):
    return call(base, "/api/chat/sessions", method="POST", status=201,
                payload={"mode": "direct_model", "provider_id": "p183", **draft})["id"]


def title(base, thread_id):
    return call(base, f"/api/chat/sessions/{thread_id}")["title"]


def suggest(base, thread_id, status=200):
    return call(base, f"/api/chat/sessions/{thread_id}/title/suggest", method="POST", payload={}, status=status)


def named_by_its_model(base, scripted):
    one = thread(base, system_prompt="Answer as a pirate p183.")
    link = f"/api/chat/sessions/{one}"
    # Nothing was said yet: nothing to take a name from, and no call is made.
    refused = suggest(base, one, 409)
    check("no message to take a title from" in refused["message"] and not scripted.asked, refused)
    scripted.reply = "First answer p183."
    first = "How do I prune an apple tree in winter, p183?"
    turn = call(base, link + "/messages", method="POST", payload={"content": first})
    check(turn["session"]["purpose"] == first, turn["session"])
    scripted.reply = "Later answer p183."
    call(base, link + "/messages", method="POST", payload={"content": "And a later question p183"})
    check(title(base, one) == "How do I prune an apple tree in winter, p183?", title(base, one))
    before = call(base, link)
    check(before["purpose"] == first and len(scripted.asked) == 2, before)
    scripted.asked.clear()
    # A message alone names nothing by the model: the call is made when asked for.
    scripted.reply = '<think>A tree, so gardening.</think>\n\n**Title: "Pruning apple trees in winter."**\nHope this helps!'
    named = suggest(base, one)
    check(named["title"] == "Pruning apple trees in winter" and named["id"] == one, named)
    check(title(base, one) == "Pruning apple trees in winter")
    # One call, to the thread's model, with the first exchange and no more.
    check(len(scripted.asked) == 1, scripted.asked)
    sent = scripted.asked[0]
    text = json.dumps(sent)
    check(sent["model"] == "named-model", sent)
    check("How do I prune an apple tree" in text and "First answer p183." in text, text)
    check("later question" not in text and "Later answer" not in text and "pirate" not in text, text)
    check("two to six words" in text, text)
    # The conversation is what it was: no message was added, nothing else was changed.
    after = call(base, link)
    check(after["messages"] == before["messages"])
    changed = {key for key in after if after[key] != before.get(key)}
    check(changed <= {"title", "updated_at"}, changed)
    # The thread's own model id is used when it has one.
    call(base, link, method="PATCH", payload={"model_id": "thread-model"})
    scripted.reply = "Apple trees"
    check(suggest(base, one)["title"] == "Apple trees" and scripted.asked[-1]["model"] == "thread-model")


def purpose_on_workflow_and_manual_overrides(base, scripted):
    workflow_id = "p183-purpose"
    save(base, chain(workflow_id, [{"id": "answer", "kind": "set", "fields": {"done": True}}]))
    one = thread(base, mode="workflow", workflow_id=workflow_id, title="Manually named")
    link = f"/api/chat/sessions/{one}"
    scripted.asked.clear()
    first = "Plan the task.\nVerify the delivery."
    turn = call(base, link + "/messages", method="POST", payload={"content": first})
    check(turn["session"]["title"] == "Manually named", turn["session"])
    check(turn["session"]["purpose"] == "Plan the task. Verify the delivery." and not scripted.asked,
          turn["session"])
    check(call(base, link + "/export?format=json")["purpose"] == turn["session"]["purpose"])

    def take_back(turn):
        return call(base, link + "/undo", method="POST", payload={"message_id": turn["user"]["id"]})

    take_back(turn)
    check("purpose" not in call(base, link), "the removed prompt must not remain in metadata")
    current = call(base, link + "/messages", method="POST", payload={"content": "Use only this replacement"})
    check(current["session"]["purpose"] == "Use only this replacement")
    call(base, link, method="PATCH", payload={"purpose": " Set by hand "})
    take_back(current)
    check(call(base, link)["purpose"] == "Set by hand")
    cleared = call(base, link, method="PATCH", payload={"purpose": ""})
    check("purpose" not in cleared)
    again = call(base, link + "/messages", method="POST", payload={"content": first})
    check("purpose" not in again["session"] and not scripted.asked, again["session"])

    bad = "Ordinary text " * 30 + "authorization" + ": synthetic"
    other = thread(base, mode="workflow", workflow_id=workflow_id)
    other_link = f"/api/chat/sessions/{other}"
    call(base, other_link + "/messages", method="POST", payload={"content": bad}, status=400)
    call(base, other_link, method="PATCH", payload={"purpose": bad}, status=400)
    detail = call(base, other_link)
    check("purpose" not in detail and detail["title"] == "Untitled thread" and not detail["messages"], detail)

    unicode_prompt = "é" * 200
    request = Request(base + other_link + "/messages/stream", json.dumps({"content": unicode_prompt}).encode(),
                      {"Content-Type": "application/json", "Accept": "text/event-stream"}, method="POST")
    with urlopen(request, timeout=40) as response:
        events = response.read().decode()
    check("event: done" in events and "event: error" not in events, events)
    detail = call(base, other_link)
    check(detail["title"] == "é" * 48 and detail["purpose"] == "é" * 140 and not scripted.asked, detail)


def talked(base, scripted, content="Which apple trees bear early, p183?", **draft):
    """A thread with a first exchange, and nothing of it in `asked`."""
    scripted.reply = "An answer p183."
    one = thread(base, **draft)
    call(base, f"/api/chat/sessions/{one}/messages", method="POST", payload={"content": content})
    scripted.asked.clear()
    return one


def kept_when_there_is_no_name(base, scripted):
    key = "sk-" + "a" * 40
    # A thread each: one asks no more than three times in a minute.
    for reply in ("", "   \n\n", '"""', "<think>still thinking about", f"The key {key}"):
        one = talked(base, scripted, title="Apple trees")
        scripted.reply = reply
        said = suggest(base, one, 502)
        check(said["error"] == "no_title" and key not in json.dumps(said), (reply, said))
        check(title(base, one) == "Apple trees", (reply, title(base, one)))
    # A long answer is cut at a word; a provider that fails names nothing.
    one = talked(base, scripted)
    scripted.reply = "words " * 200
    named = suggest(base, one)["title"]
    check(named == " ".join(["words"] * 10), named)
    scripted.reply, scripted.status = "Never used", 500
    scripted.asked.clear()
    check(suggest(base, one, 502)["error"] == "no_title" and title(base, one) == named)
    # What failed is not asked again on its own.
    check(len(scripted.asked) == 1, scripted.asked)
    scripted.status = 200


def a_notice_of_the_server_is_no_answer(base, scripted):
    """What the server writes when the model failed says nothing of the subject."""
    failed = thread(base)
    scripted.status = 500
    call(base, f"/api/chat/sessions/{failed}/messages", method="POST", payload={"content": "Which bees nest in walls?"})
    scripted.status = 200
    notice = call(base, f"/api/chat/sessions/{failed}")["messages"][-1]
    check(notice["role"] == "assistant" and "did not return a completion" in notice["content"], notice)
    scripted.asked.clear()
    scripted.reply = "Bees in walls"
    check(suggest(base, failed)["title"] == "Bees in walls")
    sent = json.dumps(scripted.asked)
    check("Which bees nest" in sent and "did not return a completion" not in sent, sent)


def asked_for(scripted, count=1):
    deadline = time.time() + 15
    while len(scripted.asked) < count and time.time() < deadline:
        time.sleep(0.02)
    check(len(scripted.asked) == count, scripted.asked)


def one_call_at_a_time(base, scripted):
    """Kept by the server: tabs and scripts that ask at once make one call between them."""
    one, other = talked(base, scripted), talked(base, scripted)
    scripted.gate, scripted.reply = threading.Event(), "Early apples"
    with ThreadPoolExecutor(max_workers=9) as pool:
        first = pool.submit(suggest, base, one)
        asked_for(scripted)
        # While the first waits, the others are refused at once and call nothing.
        for said in pool.map(lambda _: suggest(base, one, 409), range(6)):
            check("already asking for a title" in said["message"], said)
        check(len(scripted.asked) == 1, scripted.asked)
        # Another thread does not wait for this one.
        beside = pool.submit(suggest, base, other)
        asked_for(scripted, 2)
        scripted.gate.set()
        check(first.result()["title"] == "Early apples" and beside.result()["title"] == "Early apples")
    scripted.gate = None
    # Asked at the same moment, with nobody first.
    one = talked(base, scripted)
    scripted.gate = threading.Event()
    with ThreadPoolExecutor(max_workers=8) as pool:
        ways = [pool.submit(post_raw, base, one) for _ in range(8)]
        asked_for(scripted)
        time.sleep(0.5)
        check(len(scripted.asked) == 1, scripted.asked)
        scripted.gate.set()
        check(sorted(way.result()[0] for way in ways) == [200] + [409] * 7)
    scripted.gate = None


def post_raw(base, thread_id):
    request = Request(f"{base}/api/chat/sessions/{thread_id}/title/suggest", b"{}", {"Content-Type": "application/json"}, method="POST")
    try:
        with urlopen(request, timeout=60) as response:
            return response.status, json.load(response), response.headers
    except HTTPError as error:
        with error:
            return error.code, json.load(error), error.headers


def let_go_of_when_it_ends(base, scripted):
    """A provider that fails, and a caller that hangs up, leave the thread free to ask again."""
    one = talked(base, scripted)
    scripted.status = 500
    suggest(base, one, 502)
    scripted.status, scripted.gate = 200, threading.Event()
    scripted.asked.clear()
    target = urlparse(base)
    caller = socket.create_connection((target.hostname, target.port), timeout=10)
    caller.sendall(f"POST /api/chat/sessions/{one}/title/suggest HTTP/1.1\r\nHost: {target.netloc}\r\n"
                   "Content-Type: application/json\r\nContent-Length: 2\r\n\r\n{}".encode())
    asked_for(scripted)
    check(post_raw(base, one)[0] == 409)
    caller.close()
    deadline = time.time() + 10
    scripted.reply = "After a hang-up"
    # The first model call is still held back: only the thread was let go of.
    threading.Timer(1.5, scripted.gate.set).start()
    answer = post_raw(base, one)
    while answer[0] == 409 and time.time() < deadline:
        time.sleep(0.05)
        answer = post_raw(base, one)
    check(answer[0] == 200 and answer[1]["title"] == "After a hang-up", answer)
    # What the first caller asked for was not asked again for them.
    check(len(scripted.asked) == 2, scripted.asked)
    scripted.gate = None


def three_in_a_minute(base, scripted):
    one = talked(base, scripted)
    scripted.reply = "Apples"
    check([post_raw(base, one)[0] for _ in range(3)] == [200] * 3 and len(scripted.asked) == 3)
    status, said, headers = post_raw(base, one)
    check(status == 429 and said["error"] == "too_many_titles" and 1 <= int(headers["Retry-After"]) <= 60, (status, said))
    check(len(scripted.asked) == 3, scripted.asked)
    # The thread itself goes on, and another may ask.
    scripted.reply = "Another answer."
    call(base, f"/api/chat/sessions/{one}/messages", method="POST", payload={"content": "And late ones?"})
    # An answer is not held to the length of a name.
    check("max_tokens" not in scripted.asked[-1], scripted.asked[-1])
    other = talked(base, scripted)
    suggest(base, other)
    check(scripted.asked[-1]["max_tokens"] == 256, scripted.asked[-1])


def only_a_local_model(base, scripted, url, path):
    """Nothing is sent to a provider that is not local, whoever the thread began with.

    The provider is made local, and turned into a cloud one in the database, so that it
    still leads to the stand-in: a call made in error would be seen there.
    """
    provider(base, "p183-cloud", url)
    began_there = talked(base, scripted, provider_id="p183-cloud")
    began_here = talked(base, scripted)
    with sqlite3.connect(path, timeout=20) as db:
        db.execute("UPDATE model_providers SET locality='cloud' WHERE id='p183-cloud'")
    call(base, f"/api/chat/sessions/{began_here}", method="PATCH", payload={"provider_id": "p183-cloud"})
    for one in (began_there, began_here):
        before = title(base, one)
        check("only a local model" in suggest(base, one, 409)["message"])
        check(title(base, one) == before and not scripted.asked, scripted.asked)
    # Back with a local model, it may.
    call(base, f"/api/chat/sessions/{began_here}", method="PATCH", payload={"provider_id": "p183"})
    scripted.reply = "Early apples"
    check(suggest(base, began_here)["title"] == "Early apples" and len(scripted.asked) == 1)


def nothing_that_looks_like_a_secret(base, scripted, path):
    """A message is refused when it holds one; a row from elsewhere is not sent either."""
    one = talked(base, scripted)
    with sqlite3.connect(path, timeout=20) as db:
        changed = db.execute("UPDATE chat_messages SET content=? WHERE session_id=? AND role='assistant'",
                             ("Filler " * 250 + "The key is sk-" + "a" * 40, one)).rowcount
    check(changed == 1)
    said = suggest(base, one, 409)
    check("look like they hold a secret" in said["message"] and "sk-" not in said["message"], said)
    check(not scripted.asked, scripted.asked)


def a_model_that_never_answers(base, outcome):
    """Given up on by the server, and the thread may ask again. Takes the 35 seconds a call may take."""
    with model() as (silent, url):
        provider(base, "p183-silent", url)
        one = talked(base, silent, provider_id="p183-silent")
        silent.gate = threading.Event()
        silent.patience = 60
        began = time.time()
        status, said, _ = post_raw(base, one)
        took = time.time() - began
        asked = len(silent.asked)
        silent.gate.set()
        silent.gate, silent.reply = None, "In the end"
        outcome.append((status, said.get("error"), 30 < took < 50, asked, post_raw(base, one)[1].get("title")))


def a_rename_meanwhile_wins(base, scripted):
    one = talked(base, scripted)
    original = title(base, one)
    scripted.gate, scripted.reply = threading.Event(), "From the model"
    scripted.asked.clear()
    said = {}
    asking = threading.Thread(target=lambda: said.update(suggest(base, one, 409)))
    asking.start()
    deadline = time.time() + 15
    while not scripted.asked and time.time() < deadline:
        time.sleep(0.02)
    check(scripted.asked, "the model was never asked")
    # The server answers others while the model thinks.
    call(base, f"/api/chat/sessions/{one}", method="PATCH", payload={"title": "Named by hand"})
    call(base, f"/api/chat/sessions/{one}", method="PATCH", payload={"title": original, "purpose": "Written by hand"})
    scripted.gate.set()
    asking.join(30)
    scripted.gate = None
    check("renamed while a title was being suggested" in said.get("message", ""), said)
    final = call(base, f"/api/chat/sessions/{one}")
    check(final["title"] == original and final["purpose"] == "Written by hand", final)


def refused(base, scripted, url):
    scripted.asked.clear()
    provider(base, "p183-off", url, enabled=False)
    off = thread(base, provider_id="p183-off")
    call(base, f"/api/chat/sessions/{off}/messages", method="POST", payload={"content": "hello p183"})
    check("disabled" in suggest(base, off, 409)["message"])
    # A harness has no model to ask; what it is asked is its next turn.
    call(base, "/api/model-providers", method="POST", status=201, payload={
        "id": "p183-harness", "name": "Harness", "kind": "acp", "classification": "standard",
        "locality": "local", "model_id": "model", "enabled": True})
    harness = thread(base, provider_id="p183-harness")
    check("harness thread" in suggest(base, harness, 409)["message"])
    call(base, "/api/chat/sessions/chat-0000000000000000/title/suggest", method="POST", payload={}, status=404)
    check(not scripted.asked, scripted.asked)


def in_the_browser(base, scripted, url, path):
    """The button on the thread's line. Run with --browser."""
    named, empty = thread(base), thread(base)
    scripted.reply = "An answer p183."
    call(base, f"/api/chat/sessions/{named}/messages", method="POST", payload={"content": "How do I prune an apple tree?"})
    provider(base, "p183-cloud", url)
    cloud = thread(base, provider_id="p183-cloud")
    with sqlite3.connect(path, timeout=20) as db:
        db.execute("UPDATE model_providers SET locality='cloud' WHERE id='p183-cloud'")
    original_workflow = "p183-share-source"
    reader_workflow = "p183-share-reader"
    save(base, chain(original_workflow, [{"id": "finish", "kind": "set", "fields": {"ok": True}}]))
    save(base, flow(reader_workflow, "p183", provider_id="p183",
                    allowed_tools=["shared_session_message_search"]))
    shared = call(base, "/api/chat/sessions", method="POST", status=201,
                  payload={"mode": "workflow", "workflow_id": original_workflow})["id"]
    scripted.reply = "Pruning apple trees"
    subprocess.run(
        ["node", str(Path(__file__).resolve().parent / "e2e" / "phase183_thread_title.cjs")],
        check=True, timeout=90, env={**os.environ, "REDDINGTON_TITLE": json.dumps(
            {"base": base, "thread": named, "empty": empty, "cloud": cloud, "title": scripted.reply,
             "shared": shared, "reader": reader_workflow})})


def main():
    browser = "--browser" in sys.argv
    with TemporaryDirectory() as folder, model() as (scripted, url):
        path = Path(folder) / "phase183.sqlite"
        with launch(test_binary(), path) as base:
            provider(base, "p183", url)
            if browser:
                in_the_browser(base, scripted, url, path)
                print(json.dumps({"studio_phase183_thread_title_browser": "passed"}))
                return
            named_by_its_model(base, scripted)
            purpose_on_workflow_and_manual_overrides(base, scripted)
            gone = []
            waiting = threading.Thread(target=a_model_that_never_answers, args=(base, gone))
            waiting.start()
            kept_when_there_is_no_name(base, scripted)
            one_call_at_a_time(base, scripted)
            let_go_of_when_it_ends(base, scripted)
            three_in_a_minute(base, scripted)
            only_a_local_model(base, scripted, url, path)
            nothing_that_looks_like_a_secret(base, scripted, path)
            a_notice_of_the_server_is_no_answer(base, scripted)
            a_rename_meanwhile_wins(base, scripted)
            refused(base, scripted, url)
            waiting.join(90)
            check(gone == [(502, "no_title", True, 1, "In the end")], gone)
        with sqlite3.connect(path) as db:
            check(db.execute("PRAGMA user_version").fetchone()[0] == 72)
    print(json.dumps({"studio_phase183_thread_title": "passed", "checks": CHECKS}))


if __name__ == "__main__":
    sys.exit(main())
