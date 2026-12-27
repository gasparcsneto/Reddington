"""A published workflow answers `POST /v1/responses`, the newer OpenAI request shape.

It is the same run as a chat completion: `input` and `instructions` become the
messages the workflow takes, and the answer comes back as one `response` object
with one assistant message. With `stream: true` it comes as the typed events of
that API while the model writes, under the same rules as the chat stream: whole
words, redacted as the stored answer is, and `response.completed` only when what
was sent is how the stored answer reads. What a workflow cannot honour (tools of
the caller's own, a stored conversation, images) is refused before a run starts.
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
from urllib.parse import urlparse

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, wait_run
from studio_phase102_completion_stream_smoke import (FIRST, PAUSE, REPLY, SECOND, SECRET, Model, invocations, provider,
                                                     whole_answer, workflows)

KEY = "p151-publication-key-0123456789"
ORDER = ["response.created", "response.in_progress", "response.output_item.added", "response.content_part.added"]
CLOSING = ["response.output_text.done", "response.content_part.done", "response.output_item.done", "response.completed"]


def post(base, body, token=None):
    """Posts to /v1/responses. Answers `(status, body)`, or for a stream the list of
    `(seconds since the request, event name, data)`."""
    target = urlparse(base)
    connection = http.client.HTTPConnection(target.hostname, target.port, timeout=60)
    headers = {"Content-Type": "application/json"}
    if token:
        headers["Authorization"] = f"Bearer {token}"
    began = time.monotonic()
    try:
        connection.request("POST", "/v1/responses", json.dumps(body).encode(), headers)
        response = connection.getresponse()
        if not body.get("stream") or response.status != 200:
            raw = response.read()
            return response.status, json.loads(raw) if raw else None
        assert response.getheader("Content-Type", "").startswith("text/event-stream"), response.getheader("Content-Type")
        seen, name = [], None
        while True:
            line = response.readline()
            if not line:
                break
            line = line.decode().rstrip("\n")
            if line.startswith("event: "):
                name = line[len("event: "):]
            elif line.startswith("data: "):
                # The name comes before the data, as a client that reads line by line expects.
                assert name is not None, line
                seen.append((time.monotonic() - began, name, line[len("data: "):]))
            elif not line:
                name = None
        return seen
    finally:
        connection.close()


def events(seen):
    """Checks what every stream keeps to, and answers with `(when, event)` pairs."""
    assert all(data != "[DONE]" for _, _, data in seen), seen
    parsed = [(at, name, json.loads(data)) for at, name, data in seen]
    for position, (_, name, event) in enumerate(parsed):
        # The name of the server-sent event is the type in its data, and events are numbered.
        assert name == event["type"] and event["sequence_number"] == position, (position, name, event)
    assert [event["type"] for _, _, event in parsed[:4]] == ORDER, parsed[:4]
    return [(at, event) for at, _, event in parsed]


def text_of(response):
    assert [item["type"] for item in response["output"]] == ["message"], response
    message = response["output"][0]
    assert message["role"] == "assistant" and message["status"] == "completed", message
    assert [part["type"] for part in message["content"]] == ["output_text"], message
    return message["content"][0]["text"]


def plain_answer(base, database):
    status, body = post(base, {"model": "reddington/p102-live", "input": "Say it slowly."})
    assert status == 200, (status, body)
    run_id = body["reddington_run_id"]
    assert body["id"] == f"resp_reddington_{run_id}" and body["object"] == "response" and body["status"] == "completed", body
    assert body["model"] == "reddington/p102-live" and body["error"] is None and body["instructions"] is None, body
    assert abs(body["created_at"] - time.time()) < 120, body["created_at"]
    assert text_of(body) == REPLY and body["output"][0]["id"] == f"msg_reddington_{run_id}", body
    usage = body["usage"]
    assert usage["output_tokens"] > 0 and usage["total_tokens"] == usage["input_tokens"] + usage["output_tokens"], usage
    assert usage["input_tokens_details"] == {"cached_tokens": 0} and usage["output_tokens_details"] == {"reasoning_tokens": 0}
    assert body["tools"] == [] and body["tool_choice"] == "none" and body["store"] is False, body
    # The same answer as the chat-completions route gives.
    assert whole_answer(base, "p102-live", "Say it slowly.") == REPLY
    # The bare slug names the model too, and it is an ordinary run asked for over the API.
    status, bare = post(base, {"model": "p102-live", "input": "Say it slowly."})
    assert status == 200 and text_of(bare) == REPLY, bare
    assert sqlite3.connect(database).execute("SELECT trigger_source FROM runs WHERE id=?", (run_id,)).fetchone() == ("api",)

    # Instructions lead as the system's word; messages keep their order and roles.
    before = invocations(base, "p102-live")
    status, body = post(base, {"model": "reddington/p102-live", "instructions": "Answer slowly.", "input": [
        {"role": "user", "content": "Earlier question"},
        {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "Earlier answer"}]},
        {"role": "user", "content": [{"type": "input_text", "text": "Say it"}, {"type": "input_text", "text": "slowly."}]},
    ], "temperature": 0.1, "store": True, "metadata": {"ticket": "42"}, "tools": []})
    assert status == 200 and body["instructions"] == "Answer slowly." and text_of(body) == REPLY, body
    taken = call(base, f"/api/runs/{body['reddington_run_id']}")["input"]
    assert taken["messages"] == [
        {"role": "system", "content": "Answer slowly."},
        {"role": "user", "content": "Earlier question"},
        {"role": "assistant", "content": "Earlier answer"},
        {"role": "user", "content": "Say it\nslowly."},
    ], taken
    assert taken["prompt"] == "Say it\nslowly.", taken
    assert invocations(base, "p102-live") == before + 1


def live_answer(base, pieces=6, spread=0.4):
    seen = events(post(base, {"model": "reddington/p102-live", "input": "Say it slowly.", "stream": True}))
    kinds = [event["type"] for _, event in seen]
    deltas = [(at, event) for at, event in seen if event["type"] == "response.output_text.delta"]
    assert kinds == ORDER + ["response.output_text.delta"] * len(deltas) + CLOSING, kinds
    opened = seen[0][1]["response"]
    assert opened["status"] == "in_progress" and opened["output"] == [] and opened["usage"] is None, opened
    assert seen[2][1]["item"]["content"] == [] and seen[2][1]["item"]["status"] == "in_progress", seen[2]
    run_id = opened["reddington_run_id"]
    # The words came while the model wrote them: several pieces, spread over the time it took.
    assert len(deltas) >= pieces, deltas
    took = PAUSE * len(REPLY.split(" "))
    first, final, ended = deltas[0][0], deltas[-1][0], seen[-1][0]
    assert final - first >= took * spread and ended - first >= took * spread, (first, final, ended, took)
    so_far = ""
    for _, event in deltas:
        assert event["item_id"] == f"msg_reddington_{run_id}" and event["output_index"] == 0 and event["content_index"] == 0, event
        so_far += event["delta"]
        # Whole words only.
        assert REPLY.startswith(so_far) and (so_far == REPLY or REPLY[len(so_far)] == " "), (so_far, event)
    assert so_far == REPLY
    done, part, item, completed = (event for _, event in seen[-4:])
    assert done["text"] == REPLY and part["part"] == {"type": "output_text", "text": REPLY, "annotations": []}, (done, part)
    assert item["item"]["status"] == "completed" and item["item"]["content"][0]["text"] == REPLY, item
    # The last event carries the response a caller who waited would have got.
    final_response = completed["response"]
    assert final_response["status"] == "completed" and text_of(final_response) == REPLY, final_response
    assert final_response["usage"]["output_tokens"] > 0 and final_response["id"] == f"resp_reddington_{run_id}", final_response
    return {"pieces": len(deltas), "first_s": round(first, 2), "last_s": round(final, 2)}


def secret_never_leaves(base):
    status, stored = post(base, {"model": "reddington/p102-live", "input": "LEAK it"})
    stored = text_of(stored)
    assert status == 200 and SECRET not in stored and stored.count("[redacted]") >= 2, stored
    for _ in range(3):
        raw = post(base, {"model": "reddington/p102-live", "input": "LEAK it", "stream": True})
        everything = "".join(data for _, _, data in raw)
        for part in (SECRET, "sk-live", "0011223344", "abc.def.ghi", "abc.def"):
            assert part not in everything, (part, everything)
        seen = events(raw)
        sent = "".join(event["delta"] for _, event in seen if event["type"] == "response.output_text.delta")
        assert seen[-1][1]["type"] == "response.completed" and sent == stored, (sent, stored)
        assert text_of(seen[-1][1]["response"]) == stored


def other_shapes_answer_at_the_end(base):
    """A node after the model node, another output field, a branch: the answer comes in one piece."""
    for model in ("p102-shaped", "p102-field", "p102-branch"):
        status, whole = post(base, {"model": model, "input": "Say it slowly."})
        assert status == 200, (model, whole)
        seen = events(post(base, {"model": model, "input": "Say it slowly.", "stream": True}))
        deltas = [(at, event["delta"]) for at, event in seen if event["type"] == "response.output_text.delta"]
        assert len(deltas) == 1 and deltas[0][1] == text_of(whole), (model, deltas, whole)
        assert deltas[0][0] >= PAUSE * len(REPLY.split(" ")) * 0.8, (model, deltas)
        assert text_of(seen[-1][1]["response"]) == text_of(whole), model


def what_fails(base):
    # A second attempt that says the same from the start: the stream goes on to its end.
    seen = events(post(base, {"model": "p102-retry", "input": "FLAKY please", "stream": True}))
    assert seen[-1][1]["type"] == "response.completed" and text_of(seen[-1][1]["response"]) == REPLY, seen[-1]
    # A second attempt that says something else: sent words cannot be taken back, so the
    # stream ends with a failed response and never with a completed one.
    seen = events(post(base, {"model": "p102-retry", "input": "DRIFT please", "stream": True}))
    kinds = [event["type"] for _, event in seen]
    assert kinds[-1] == "response.failed" and not set(kinds) & set(CLOSING), kinds
    failed = seen[-1][1]["response"]
    assert failed["status"] == "failed" and failed["output"] == [] and failed["usage"] is None, failed
    assert failed["error"]["code"] == "server_error" and "(answer_changed)" in failed["error"]["message"], failed
    sent = "".join(event["delta"] for _, event in seen if event["type"] == "response.output_text.delta")
    assert sent and FIRST.startswith(sent) and not SECOND.startswith(sent), sent
    run = wait_run(base, failed["reddington_run_id"])
    assert run["state"] == "succeeded" and run["output"]["ask"]["reply"].strip() == SECOND, run["output"]
    # A run that fails: a failed response and no text; for a caller who waits, an error and no response object.
    seen = events(post(base, {"model": "p102-live", "input": "BROKEN", "stream": True}))
    kinds = [event["type"] for _, event in seen]
    assert kinds == ORDER + ["response.failed"], kinds
    assert "(run_failed)" in seen[-1][1]["response"]["error"]["message"], seen[-1]
    status, body = post(base, {"model": "p102-live", "input": "BROKEN"})
    assert status == 502 and body["error"]["code"] == "run_failed" and "output" not in body, (status, body)
    # The run happened. A client that retries a 5xx by itself is told not to: asking again is
    # another run. On the chat-completions route as well.
    target = urlparse(base)
    for path, body in (("/v1/responses", {"model": "p102-live", "input": "BROKEN"}),
                       ("/v1/chat/completions", {"model": "p102-live", "messages": [{"role": "user", "content": "BROKEN"}]})):
        connection = http.client.HTTPConnection(target.hostname, target.port, timeout=60)
        connection.request("POST", path, json.dumps(body).encode(), {"Content-Type": "application/json"})
        response = connection.getresponse()
        response.read()
        assert response.status == 502 and response.getheader("x-should-retry") == "false", (path, response.status, response.getheaders())
        connection.close()


def what_is_refused(base, database):
    count = lambda: sqlite3.connect(database).execute("SELECT COUNT(*) FROM runs").fetchone()[0]
    before = count()
    for body, word in (
        ({"input": [{"role": "user", "content": [{"type": "input_image", "image_url": "data:image/png;base64,AAAA"}]}]}, "input_image"),
        ({"input": "x", "tools": [{"type": "web_search"}]}, "tools are not supported"),
        ({"input": "x", "previous_response_id": "resp_reddington_1"}, "not stored"),
        ({"input": "x", "conversation": "conv_1"}, "not stored"),
        ({"input": "x", "background": True}, "background"),
        ({"input": [{"type": "function_call_output", "call_id": "c", "output": "1"}]}, "function_call_output"),
        ({"input": [{"role": "assistant", "content": "only me"}]}, "user message"),
        ({"input": ""}, "user message"),
        ({}, "input must be"),
    ):
        for stream in (False, True):
            status, answer = post(base, {"model": "p102-live", **body, "stream": stream})
            assert status == 400 and word in json.dumps(answer), (body, status, answer)
    status, answer = post(base, {"model": "Not A Slug!", "input": "x"})
    assert status == 400, (status, answer)
    status, answer = post(base, {"model": "reddington/p151-nobody", "input": "x"})
    assert status == 404, (status, answer)
    # None of these started a run.
    assert count() == before, (before, count())
    # A publication with a key answers only its holder.
    for token in (None, "wrong-key", KEY[:-1]):
        status, answer = post(base, {"model": "p151-locked", "input": "Say it slowly."}, token=token)
        assert status == 401, (token, status, answer)
        status, answer = post(base, {"model": "p151-locked", "input": "Say it slowly.", "stream": True}, token=token)
        assert status == 401, (token, status, answer)
    assert count() == before
    status, answer = post(base, {"model": "p151-locked", "input": "Say it slowly."}, token=KEY)
    assert status == 200 and text_of(answer) == REPLY, (status, answer)
    seen = events(post(base, {"model": "p151-locked", "input": "Say it slowly.", "stream": True}, token=KEY))
    assert seen[-1][1]["type"] == "response.completed", seen[-1]


def caller_hangs_up(base):
    """The caller leaves after the first words. The run still ends and is still counted."""
    before = invocations(base, "p102-live")
    target = urlparse(base)
    connection = http.client.HTTPConnection(target.hostname, target.port, timeout=30)
    body = {"model": "reddington/p102-live", "stream": True, "input": "Say it slowly."}
    connection.request("POST", "/v1/responses", json.dumps(body).encode(), {"Content-Type": "application/json"})
    response = connection.getresponse()
    run_id, words = None, 0
    while words < 2:
        line = response.readline().decode()
        if line.startswith("data: "):
            event = json.loads(line[len("data: "):])
            run_id = run_id or event.get("response", {}).get("reddington_run_id")
            words += event["type"] == "response.output_text.delta"
    connection.close()
    run = wait_run(base, run_id)
    assert run["state"] == "succeeded" and run["output"]["ask"]["reply"] == REPLY, run
    deadline = time.time() + 10
    while invocations(base, "p102-live") == before and time.time() < deadline:
        time.sleep(0.05)
    assert invocations(base, "p102-live") == before + 1, (before, invocations(base, "p102-live"))


def publish_locked(base):
    from studio_phase60_stop_and_respond_smoke import chain, save
    save(base, chain("p151-locked", [{"id": "ask", "kind": "llm", "retry": {"max_retries": 0, "backoff_ms": 10},
                                      "model": {"provider_id": "p102-model", "prompt": "{{input.prompt}}"}}]))
    call(base, "/api/workflows/p151-locked/publish", method="POST", status=201,
         payload={"slug": "p151-locked", "title": "Locked", "mode": "chat", "auth_env_var": "P151_PUBLICATION_KEY"})


def main():
    os.environ["P151_PUBLICATION_KEY"] = KEY
    peer = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=peer.serve_forever, daemon=True).start()
    peer_url = f"http://127.0.0.1:{peer.server_address[1]}"
    binary = test_binary()
    try:
        with TemporaryDirectory() as tmp:
            database = Path(tmp) / "responses.sqlite"
            with launch(binary, database) as base:
                provider(base, peer_url)
                workflows(base, "p102-model")
                publish_locked(base)
                plain_answer(base, database)
                live = live_answer(base)
                secret_never_leaves(base)
                other_shapes_answer_at_the_end(base)
                what_fails(base)
                what_is_refused(base, database)
                caller_hangs_up(base)
            # The key of the publication is nowhere in what was stored.
            for path in Path(tmp).glob("responses.sqlite*"):
                assert KEY.encode() not in path.read_bytes(), path
            # The same with the model called from a separate worker process.
            apart = Path(tmp) / "apart.sqlite"
            with launch(binary, apart, worker_mode="external") as base:
                provider(base, peer_url)
                workflows(base, "p102-model")
                with launch(binary, apart, command=("worker",), worker_mode="external"):
                    live_apart = live_answer(base, pieces=3, spread=0.2)
    finally:
        peer.shutdown()
    print(json.dumps({"studio_phase151_responses_api": "passed", "live": live, "live_separate_worker": live_apart}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
