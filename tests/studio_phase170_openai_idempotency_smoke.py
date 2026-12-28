"""Phase 170: an OpenAI-shaped request that is safe to send again.

`POST /v1/chat/completions` and `POST /v1/responses` read the caller's
`Idempotency-Key`, as `POST /api/run/{slug}` does since Phase 163. A request
sent again with its key is the run the first one started: nothing runs twice,
and the object answered is the one the first request was answered with.
Without the header, as before. A real server and a stand-in model on this
machine; nothing leaves it.
"""
import http.client
import json
import os
import sqlite3
import sys
import threading
import time
from http.server import ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.parse import urlsplit

from server_harness import launch, test_binary
from studio_phase52_run_ceilings_smoke import call, chain, save
from studio_phase60_stop_and_respond_smoke import chain as chain29, transform
from studio_phase102_completion_stream_smoke import REPLY, Model, invocations, provider, workflows
from studio_phase163_published_idempotency_smoke import KEY_HEADER, REPLAYED, post, rows, runs_of

CHECKS = 0
AUTH_ENV = "P170_PUBLICATION_KEY"
CHAT = "/v1/chat/completions"
RESPONSES = "/v1/responses"


def check(condition, detail=None):
    global CHECKS
    CHECKS += 1
    assert condition, detail


def body_for(path, slug, prompt, stream=False):
    body = {"model": f"reddington/{slug}"}
    if path == CHAT:
        body["messages"] = [{"role": "user", "content": prompt}]
    else:
        body["input"] = prompt
    if stream:
        body["stream"] = True
    return body


def ask(base, path, slug, prompt, key=None, status=200, **extra):
    """One request that waits for the whole answer: (body, whether it says it is a repeat)."""
    headers = dict(extra)
    if key is not None:
        headers[KEY_HEADER] = key
    got, body, answered = post(base, path, body_for(path, slug, prompt), headers)
    check(got == status, (path, slug, key, got, status, body))
    return body, answered.get(REPLAYED.lower())


def text_of(path, body):
    if path == CHAT:
        return body["choices"][0]["message"]["content"]
    return "".join(part["text"] for item in body["output"] for part in item["content"])


def stream(base, path, slug, prompt, key=None):
    """A streamed request: (data frames with when each came, whether it says it is a repeat)."""
    target = urlsplit(base)
    connection = http.client.HTTPConnection(target.hostname, target.port, timeout=60)
    began = time.monotonic()
    headers = {"Content-Type": "application/json"}
    if key is not None:
        headers[KEY_HEADER] = key
    try:
        connection.request("POST", path, json.dumps(body_for(path, slug, prompt, stream=True)).encode(), headers)
        response = connection.getresponse()
        check(response.status == 200 and response.getheader("Content-Type", "").startswith("text/event-stream"),
              (response.status, response.getheader("Content-Type")))
        seen = []
        while True:
            line = response.readline()
            if not line:
                break
            line = line.decode().rstrip("\n")
            if line.startswith("data: "):
                seen.append((time.monotonic() - began, line[len("data: "):]))
        return seen, response.getheader(REPLAYED)
    finally:
        connection.close()


def streamed(path, seen):
    """What a stream said: its text pieces (with when each came) and the id of the object."""
    if path == CHAT:
        check(seen[-1][1] == "[DONE]", seen[-1])
        frames = [(at, json.loads(data)) for at, data in seen[:-1]]
        pieces = [(at, frame["choices"][0]["delta"]["content"]) for at, frame in frames
                  if frame.get("choices") and frame["choices"][0]["delta"].get("content")]
        return pieces, frames[0][1]["id"]
    frames = [(at, json.loads(data)) for at, data in seen]
    pieces = [(at, frame["delta"]) for at, frame in frames if frame.get("type") == "response.output_text.delta"]
    check(frames[-1][1]["type"] == "response.completed", frames[-1])
    return pieces, frames[-1][1]["response"]["id"]


def answer(value):
    return {"id": "answer", "kind": "set", "fields": {"version": value}}


def sent_again(base, database, path, tag):
    """The same request twice: two runs without a key, one with."""
    slug = "p170-echo"
    before = runs_of(database, slug)
    first, replayed = ask(base, path, slug, f"{tag} plain")
    second, _ = ask(base, path, slug, f"{tag} plain")
    check(replayed is None and first["id"] != second["id"], (first["id"], second["id"]))
    check(runs_of(database, slug) == before + 2)

    key = f"{tag}-order-17"
    counted = invocations(base, slug)
    first, replayed = ask(base, path, slug, f"{tag} keyed", key)
    check(replayed is None, replayed)
    time.sleep(1.1)  # `created` is in seconds: a repeat that took the time of its own request would differ
    again, replayed = ask(base, path, slug, f"{tag} keyed", key)
    check(replayed == "true", replayed)
    # The object answered is the first one: its id, its time, its text, what it cost.
    check(again == first, (first, again))
    check(runs_of(database, slug) == before + 3)
    # Each request is counted as a call of the publication, as on the run endpoint.
    check(invocations(base, slug) == counted + 2, (counted, invocations(base, slug)))

    # The key with another question is refused, and starts nothing.
    refused, replayed = ask(base, path, slug, f"{tag} another question", key, status=409)
    check("error" in json.dumps(refused) and replayed is None, refused)
    # A key that is no key is refused, not read as "no key".
    for bad in ("with space", "x" * 256, "tab\there", ""):
        refused, replayed = ask(base, path, slug, f"{tag} bad", bad, status=400)
        check(replayed is None, (bad, refused))
    status, refused, _ = post(base, path, body_for(path, slug, f"{tag} bad"),
                              raw_headers=[(KEY_HEADER, "caf\u00e9".encode("latin-1"))])
    check(status == 400, (status, refused))
    check(runs_of(database, slug) == before + 3)
    return first


def one_key_one_run(base, database):
    """A key names one run of the publication, whichever of its endpoints the request came to."""
    slug = "p170-echo"
    before = runs_of(database, slug)
    chat, _ = ask(base, CHAT, slug, "the same words", "shared-1")
    # The same words to the other endpoint are the same input: the same run, in that endpoint's shape.
    response, replayed = ask(base, RESPONSES, slug, "the same words", "shared-1")
    check(replayed == "true" and response["object"] == "response", response)
    check(text_of(RESPONSES, response) == text_of(CHAT, chat), (chat, response))
    check(response["reddington_run_id"] == chat["reddington_run_id"], (chat, response))
    check(runs_of(database, slug) == before + 1)
    # The workflow's own endpoint is given another input (it has no messages): refused.
    status, refused, _ = post(base, f"/api/run/{slug}", {"prompt": "the same words"}, {KEY_HEADER: "shared-1"})
    check(status == 409, (status, refused))
    # And a key first used there is the same key here.
    status, made, _ = post(base, f"/api/run/{slug}", {"prompt": "from the run endpoint"}, {KEY_HEADER: "shared-2"})
    check(status == 200, made)
    refused, _ = ask(base, CHAT, slug, "from the run endpoint", "shared-2", status=409)
    check(runs_of(database, slug) == before + 2, refused)


def while_it_runs(base, database, path, tag):
    """Sent again before the first was answered, and many at once: one run."""
    slug = "p170-slow"
    before = runs_of(database, slug)
    answers = []

    def one():
        body, replayed = ask(base, path, slug, f"{tag} at once", f"{tag}-at-once")
        answers.append((body["id"], replayed))

    threads = [threading.Thread(target=one) for _ in range(6)]
    for index, thread in enumerate(threads):
        thread.start()
        if index == 0:
            time.sleep(0.3)  # the first is under way when the others arrive
    for thread in threads:
        thread.join()
    check(len(answers) == 6 and len({run for run, _ in answers}) == 1, answers)
    check(sorted(str(replayed) for _, replayed in answers) == ["None"] + ["true"] * 5, answers)
    check(runs_of(database, slug) == before + 1)


def no_answer_twice(base, database, path, tag):
    """A run that gave no answer gives none again; it is not tried again under its key."""
    slug = "p170-broken"
    before = runs_of(database, slug)
    status, first, headers = post(base, path, body_for(path, slug, f"{tag} broken"), {KEY_HEADER: f"{tag}-broken"})
    check(status >= 400 and "error" in first and REPLAYED.lower() not in headers, (status, first))
    status_again, again, headers = post(base, path, body_for(path, slug, f"{tag} broken"), {KEY_HEADER: f"{tag}-broken"})
    check((status_again, again) == (status, first) and headers.get(REPLAYED.lower()) == "true", (status_again, again))
    check(runs_of(database, slug) == before + 1)


def a_stream_sent_again(base, database, path, tag):
    """The first request is answered while the model writes; a repeat gets the stored answer."""
    slug = "p102-live"
    before = runs_of(database, slug)
    key = f"{tag}-live"
    seen, replayed = stream(base, path, slug, "Say it slowly.", key)
    pieces, first_id = streamed(path, seen)
    check(replayed is None and len(pieces) >= 6 and pieces[-1][0] - pieces[0][0] >= 0.4, pieces)
    check("".join(text for _, text in pieces) == REPLY, pieces)
    # Sent again as a stream: the same object, its text in one piece, and nothing run.
    seen, replayed = stream(base, path, slug, "Say it slowly.", key)
    pieces, again_id = streamed(path, seen)
    check(replayed == "true" and again_id == first_id, (first_id, again_id))
    check([text for _, text in pieces] == [REPLY], pieces)
    # Sent again without a stream: the same object, whole.
    whole, replayed = ask(base, path, slug, "Say it slowly.", key)
    check(replayed == "true" and whole["id"] == first_id and text_of(path, whole) == REPLY, whole)
    check(runs_of(database, slug) == before + 1)
    # A repeat that arrives while the model is still writing follows the same run to its end.
    key = f"{tag}-live-early"
    got = {}

    def early():
        got["first"] = stream(base, path, slug, "Say it slowly.", key)

    thread = threading.Thread(target=early)
    thread.start()
    time.sleep(0.5)
    seen, replayed = stream(base, path, slug, "Say it slowly.", key)
    thread.join()
    late_pieces, late_id = streamed(path, seen)
    first_pieces, early_id = streamed(path, got["first"][0])
    check(replayed == "true" and got["first"][1] is None and late_id == early_id, (early_id, late_id))
    check("".join(text for _, text in late_pieces) == REPLY == "".join(text for _, text in first_pieces), late_pieces)
    check(runs_of(database, slug) == before + 2)


def signed(base, database, path, tag):
    """A publication that asks for a key of its own: no run is named for a caller who has none."""
    slug = "p170-locked"
    token = os.environ[AUTH_ENV]
    before = runs_of(database, slug)
    first, replayed = ask(base, path, slug, f"{tag} locked", f"{tag}-locked", Authorization=f"Bearer {token}")
    check(replayed is None, first)
    status, refused, headers = post(base, path, body_for(path, slug, f"{tag} locked"), {KEY_HEADER: f"{tag}-locked"})
    check(status == 401 and REPLAYED.lower() not in headers and first["id"] not in json.dumps(refused), (status, refused))
    status, refused, headers = post(base, path, body_for(path, slug, f"{tag} locked"),
                                    {KEY_HEADER: f"{tag}-locked", "Authorization": "Bearer wrong"})
    check(status == 401 and REPLAYED.lower() not in headers, (status, refused))
    again, replayed = ask(base, path, slug, f"{tag} locked", f"{tag}-locked", Authorization=f"Bearer {token}")
    check(replayed == "true" and again == first, again)
    check(runs_of(database, slug) == before + 1)


def stored(database, keys):
    """A key is stored as the endpoint stores it since Phase 163: hashed, under the publication's domain."""
    kept = rows(database, "SELECT idempotency_key, idempotency_domain FROM runs WHERE idempotency_key IS NOT NULL")
    check(len(kept) >= len(keys), len(kept))
    for text, domain in kept:
        check(text.startswith("p:") and len(text) == 42 and (domain or "").startswith("published:"), (text, domain))
    for name in (database, Path(str(database) + "-wal")):
        if name.exists():
            data = name.read_bytes()
            for key in keys:
                check(key.encode() not in data, (name.name, key))
            check(os.environ[AUTH_ENV].encode() not in data, name.name)
    with sqlite3.connect(database, timeout=20) as connection:
        check(connection.execute("PRAGMA user_version").fetchone()[0] == 73)


def main():
    os.environ[AUTH_ENV] = "p170-" + os.urandom(12).hex()
    peer = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=peer.serve_forever, daemon=True).start()
    with TemporaryDirectory() as tmp:
        database = Path(tmp) / "phase170.sqlite"
        with launch(test_binary(), database) as base:
            provider(base, f"http://127.0.0.1:{peer.server_address[1]}")
            workflows(base, "p102-model")
            save(base, chain("p170-echo", [answer("one")]))
            save(base, chain("p170-slow", [{"id": "pause", "kind": "wait", "wait_ms": 1_500}, answer("slow")]))
            save(base, chain("p170-locked", [answer("locked")]))
            save(base, chain29("p170-broken", [transform("stop", operation="stop_error", template="no answer today")]))
            for slug, extra in (("p170-echo", {}), ("p170-slow", {}), ("p170-broken", {}),
                                ("p170-locked", {"auth_env_var": AUTH_ENV})):
                call(base, f"/api/workflows/{slug}/publish", method="POST", status=201,
                     payload={"slug": slug, "title": slug, "mode": "chat", **extra})
            for path, tag in ((CHAT, "chat"), (RESPONSES, "resp")):
                sent_again(base, database, path, tag)
                while_it_runs(base, database, path, tag)
                no_answer_twice(base, database, path, tag)
                a_stream_sent_again(base, database, path, tag)
                signed(base, database, path, tag)
            one_key_one_run(base, database)
            stored(database, ["chat-order-17", "resp-order-17", "shared-1", "chat-live", "resp-locked"])
    peer.shutdown()
    print(json.dumps({"studio_phase170_openai_idempotency": "passed", "checks": CHECKS}))


if __name__ == "__main__":
    sys.exit(main())
