"""A thread asks its own model for a name, through the real server: one call,
only when asked for, with the first message and its answer and nothing else;
what cannot be a name leaves the old one, and so does a rename made while the
model was answering."""
import json
import os
import sqlite3
import subprocess
import sys
import threading
import time
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call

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

    def log_message(self, format, *args):
        return

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers.get("Content-Length", "0"))) or b"{}")
        kind = type(self)
        kind.asked.append(request)
        if kind.gate:
            kind.gate.wait(20)
        body = json.dumps({"choices": [{"message": {"content": kind.reply}, "finish_reason": "stop"}]}).encode()
        self.send_response(kind.status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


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
    call(base, link + "/messages", method="POST", payload={"content": "How do I prune an apple tree in winter, p183?"})
    scripted.reply = "Later answer p183."
    call(base, link + "/messages", method="POST", payload={"content": "And a later question p183"})
    check(title(base, one) == "How do I prune an apple tree in winter, p183?", title(base, one))
    before = call(base, link)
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
    return one


def kept_when_there_is_no_name(base, scripted, one):
    key = "sk-" + "a" * 40
    for reply in ("", "   \n\n", '"""', "<think>still thinking about", f"The key {key}"):
        scripted.reply = reply
        said = suggest(base, one, 502)
        check(said["error"] == "no_title" and key not in json.dumps(said), (reply, said))
        check(title(base, one) == "Apple trees", (reply, title(base, one)))
    # A long answer is cut at a word; a provider that fails names nothing.
    scripted.reply = "words " * 200
    named = suggest(base, one)["title"]
    check(named == " ".join(["words"] * 10), named)
    scripted.reply, scripted.status = "Never used", 500
    check(suggest(base, one, 502)["error"] == "no_title" and title(base, one) == named)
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


def a_rename_meanwhile_wins(base, scripted, one):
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
    scripted.gate.set()
    asking.join(30)
    scripted.gate = None
    check("renamed while a title was being suggested" in said.get("message", ""), said)
    check(title(base, one) == "Named by hand")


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


def in_the_browser(base, scripted):
    """The button on the thread's line. Run with --browser."""
    named, empty = thread(base), thread(base)
    scripted.reply = "An answer p183."
    call(base, f"/api/chat/sessions/{named}/messages", method="POST", payload={"content": "How do I prune an apple tree?"})
    scripted.reply = "Pruning apple trees"
    subprocess.run(
        ["node", str(Path(__file__).resolve().parent / "e2e" / "phase183_thread_title.cjs")],
        check=True, timeout=90, env={**os.environ, "REDDINGTON_TITLE": json.dumps(
            {"base": base, "thread": named, "empty": empty, "title": scripted.reply})})


def main():
    browser = "--browser" in sys.argv
    with TemporaryDirectory() as folder, model() as (scripted, url):
        path = Path(folder) / "phase183.sqlite"
        with launch(test_binary(), path) as base:
            provider(base, "p183", url)
            if browser:
                in_the_browser(base, scripted)
                print(json.dumps({"studio_phase183_thread_title_browser": "passed"}))
                return
            one = named_by_its_model(base, scripted)
            kept_when_there_is_no_name(base, scripted, one)
            a_notice_of_the_server_is_no_answer(base, scripted)
            a_rename_meanwhile_wins(base, scripted, one)
            refused(base, scripted, url)
        with sqlite3.connect(path) as db:
            check(db.execute("PRAGMA user_version").fetchone()[0] == 72)
    print(json.dumps({"studio_phase183_thread_title": "passed", "checks": CHECKS}))


if __name__ == "__main__":
    sys.exit(main())
