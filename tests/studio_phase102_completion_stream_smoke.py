"""`stream: true` on the published OpenAI-compatible route sends the answer while the model writes it.

A workflow that ends in one model node streams that node's text, whole words
only and redacted as the stored answer is. Every other workflow still gets its
answer in one piece when the run ends. Whatever was sent, the stream ends with
`stop` only when it is how the stored answer reads.
"""
import http.client
import json
import sqlite3
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.parse import urlparse

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, save, wait_run

PAUSE = 0.12
REPLY = "The quick answer arrives one word at a time, as it is written."
SECRET = "sk-live-0011223344"
LEAKY = f"Here it is: the key is {SECRET} and Authorization: Bearer abc.def.ghi\nNext line is fine."
FIRST = "First try said one thing"
SECOND = "Second try says another thing entirely."
CALLS = {}
LOCK = threading.Lock()


def pieces(text, size):
    return [text[at:at + size] for at in range(0, len(text), size)]


class Model(BaseHTTPRequestHandler):
    """An OpenAI-compatible model that takes its time: one piece of the reply every `PAUSE` seconds."""

    def log_message(self, format, *args):
        return

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers.get("Content-Length", "0"))) or b"{}")
        prompt = json.dumps(request.get("messages", []))
        if "BROKEN" in prompt:
            raw = json.dumps({"error": {"message": "the model is on fire"}}).encode()
            self.send_response(500)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(raw)))
            self.end_headers()
            self.wfile.write(raw)
            return
        with LOCK:
            key = next((word for word in ("FLAKY", "DRIFT") if word in prompt), None)
            earlier = CALLS.get(key, 0)
            if key:
                CALLS[key] = earlier + 1
        # FLAKY and DRIFT break off on the first call. The second FLAKY call says
        # the same from the start; the second DRIFT call says something else.
        dies = key is not None and earlier == 0
        if "LEAK" in prompt:
            parts = pieces(LEAKY, 3)
        elif key == "DRIFT":
            parts = [word + " " for word in (FIRST if dies else SECOND).split(" ")]
        else:
            parts = [word + " " for word in REPLY.split(" ")]
            parts[-1] = parts[-1].rstrip()
        if dies:
            parts = parts[:4]
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        try:
            for part in parts:
                frame = json.dumps({"choices": [{"delta": {"content": part}}]})
                self.wfile.write(f"data: {frame}\n\n".encode())
                self.wfile.flush()
                time.sleep(PAUSE if "LEAK" not in prompt else 0.01)
            end = json.dumps({"error": {"message": "lost the thread"}}) if dies else "[DONE]"
            self.wfile.write(f"data: {end}\n\n".encode())
            self.wfile.flush()
        except (BrokenPipeError, ConnectionResetError):
            pass


def ask(base, model, prompt, stream):
    """Posts a chat completion. For a stream, answers with `(seconds since the request, frame)` pairs."""
    target = urlparse(base)
    connection = http.client.HTTPConnection(target.hostname, target.port, timeout=60)
    began = time.monotonic()
    body = {"model": f"reddington/{model}", "messages": [{"role": "user", "content": prompt}]}
    if stream:
        body["stream"] = True
    try:
        connection.request("POST", "/v1/chat/completions", json.dumps(body).encode(), {"Content-Type": "application/json"})
        response = connection.getresponse()
        if not stream:
            return response.status, json.loads(response.read())
        assert response.status == 200 and response.getheader("Content-Type", "").startswith("text/event-stream"), response.status
        seen = []
        while True:
            line = response.readline()
            if not line:
                break
            line = line.decode().rstrip("\n")
            if line.startswith("data: "):
                seen.append((time.monotonic() - began, line[len("data: "):]))
        return seen
    finally:
        connection.close()


def read(seen):
    """Splits a stream into its content pieces (with when each came), its last frame and the run's id."""
    assert seen[-1][1] == "[DONE]", seen
    frames = [(at, json.loads(data)) for at, data in seen[:-1]]
    opening = frames[0][1]
    assert opening["choices"][0]["delta"] == {"role": "assistant", "content": ""}, opening
    content = [(at, frame["choices"][0]["delta"]["content"]) for at, frame in frames[1:]
               if "choices" in frame and frame["choices"][0]["delta"].get("content")]
    return content, frames[-1], opening["reddington_run_id"]


def whole_answer(base, model, prompt):
    status, body = ask(base, model, prompt, stream=False)
    assert status == 200, (status, body)
    return body["choices"][0]["message"]["content"]


def live_answer(base, model="p102-live", pieces=6, spread=0.4):
    """`pieces` and `spread` say how live is live enough: at least that many pieces of text, the
    first and the last at least that share of the model's writing time apart."""
    content, (ended, last), _ = read(ask(base, model, "Say it slowly.", stream=True))
    text = "".join(piece for _, piece in content)
    assert text == REPLY, text
    # The words came while the model wrote them: several pieces, spread over the time the model took.
    assert len(content) >= pieces, content
    took = PAUSE * len(REPLY.split(" "))
    first, final = content[0][0], content[-1][0]
    assert final - first >= took * spread, (first, final, took)
    assert ended - first >= took * spread, (first, ended, took)
    # Whole words only: every piece ends where a word ends.
    so_far = ""
    for _, piece in content:
        so_far += piece
        assert REPLY.startswith(so_far) and (so_far == REPLY or REPLY[len(so_far)] == " "), (so_far, piece)
    choice = last["choices"][0]
    assert choice["finish_reason"] == "stop" and choice["delta"] == {}, last
    assert last["usage"]["completion_tokens"] > 0, last
    # The same answer as a caller who waits for the whole object.
    assert whole_answer(base, model, "Say it slowly.") == REPLY
    return {"pieces": len(content), "first_s": round(first, 2), "last_s": round(final, 2)}


def secret_never_leaves(base):
    stored = whole_answer(base, "p102-live", "LEAK it")
    assert SECRET not in stored and "abc.def.ghi" not in stored and stored.count("[redacted]") >= 2, stored
    assert stored.endswith("Next line is fine."), stored
    for _ in range(3):
        seen = ask(base, "p102-live", "LEAK it", stream=True)
        content, (_, last), _ = read(seen)
        assert last["choices"][0]["finish_reason"] == "stop", last
        # Not in any frame, not even in pieces: the model sent the key three characters at a time.
        everything = "".join(data for _, data in seen)
        for part in (SECRET, "sk-live", "0011223344", "abc.def.ghi", "abc.def"):
            assert part not in everything, (part, everything)
        assert "".join(piece for _, piece in content) == stored, content
        assert len(content) >= 3, content


def other_shapes_answer_at_the_end(base):
    """A node after the model node, another output field, or a branch: the answer comes in one piece."""
    for model in ("p102-shaped", "p102-field", "p102-branch"):
        expected = whole_answer(base, model, "Say it slowly.")
        content, (ended, last), _ = read(ask(base, model, "Say it slowly.", stream=True))
        assert last["choices"][0]["finish_reason"] == "stop", (model, last)
        assert len(content) == 1 and content[0][1] == expected, (model, content, expected)
        assert ended - content[0][0] < PAUSE, (model, content, ended)
        assert content[0][0] >= PAUSE * len(REPLY.split(" ")) * 0.8, (model, content)
    assert whole_answer(base, "p102-shaped", "Say it slowly.") == REPLY


def second_attempt(base):
    # The first attempt breaks off after four words; the second says the same from the start.
    # What was sent is how the stored answer begins, so the stream goes on to its end.
    content, (_, last), run_id = read(ask(base, "p102-retry", "FLAKY please", stream=True))
    assert last["choices"][0]["finish_reason"] == "stop", last
    assert "".join(piece for _, piece in content) == REPLY, content
    run = call(base, f"/api/runs/{run_id}")
    assert run["state"] == "succeeded" and next(s for s in run["steps"] if s["node_id"] == "ask")["attempt"] == 2, run["steps"]
    # A second attempt that says something else: sent words cannot be taken back, so the stream
    # ends with an error and never with `stop`. The run itself has the second answer.
    seen = ask(base, "p102-retry", "DRIFT please", stream=True)
    assert seen[-1][1] == "[DONE]", seen
    frames = [json.loads(data) for _, data in seen[:-1]]
    assert frames[-1]["error"]["code"] == "answer_changed", frames[-1]
    assert not any(frame.get("choices", [{}])[0].get("finish_reason") for frame in frames), frames
    sent = "".join(frame["choices"][0]["delta"].get("content", "") for frame in frames if "choices" in frame)
    assert sent and FIRST.startswith(sent) and not SECOND.startswith(sent), sent
    run = wait_run(base, frames[-1]["reddington_run_id"])
    assert run["state"] == "succeeded" and run["output"]["ask"]["reply"].strip() == SECOND, run["output"]
    # A run that fails gives an error frame and no text.
    seen = ask(base, "p102-live", "BROKEN", stream=True)
    frames = [json.loads(data) for _, data in seen[:-1]]
    assert frames[-1]["error"]["code"] == "run_failed", frames
    assert not any(frame["choices"][0]["delta"].get("content") for frame in frames if "choices" in frame), frames


def caller_hangs_up(base):
    """The caller leaves after the first words. The run still ends and is still counted."""
    before = invocations(base, "p102-live")
    target = urlparse(base)
    connection = http.client.HTTPConnection(target.hostname, target.port, timeout=30)
    body = {"model": "reddington/p102-live", "stream": True, "messages": [{"role": "user", "content": "Say it slowly."}]}
    connection.request("POST", "/v1/chat/completions", json.dumps(body).encode(), {"Content-Type": "application/json"})
    response = connection.getresponse()
    run_id, words = None, 0
    while words < 2:
        line = response.readline().decode()
        if line.startswith("data: "):
            frame = json.loads(line[len("data: "):])
            run_id = frame["reddington_run_id"]
            words += bool(frame["choices"][0]["delta"].get("content"))
    connection.close()
    run = wait_run(base, run_id)
    assert run["state"] == "succeeded" and run["output"]["ask"]["reply"] == REPLY, run
    deadline = time.time() + 10
    while invocations(base, "p102-live") == before and time.time() < deadline:
        time.sleep(0.05)
    assert invocations(base, "p102-live") == before + 1, (before, invocations(base, "p102-live"))


def invocations(base, slug):
    return next(app for app in call(base, "/api/published") if app["slug"] == slug)["invocation_count"]


def workflows(base, provider):
    ask_node = {"id": "ask", "kind": "llm", "retry": {"max_retries": 0, "backoff_ms": 10},
                "model": {"provider_id": provider, "prompt": "{{input.prompt}}"}}
    shapes = {
        "p102-live": [ask_node],
        "p102-shaped": [ask_node, {"id": "shape", "kind": "set", "fields": {"checked": True}}],
        "p102-field": [{**ask_node, "model": {**ask_node["model"], "output_field": "text"}}],
        "p102-branch": [{**ask_node, "on_error": "continue"}],
        "p102-retry": [{**ask_node, "retry": {"max_retries": 1, "backoff_ms": 10}}],
    }
    for slug, nodes in shapes.items():
        save(base, chain(slug, nodes))
        call(base, f"/api/workflows/{slug}/publish", method="POST", status=201,
             payload={"slug": slug, "title": slug, "mode": "chat"})


def provider(base, peer_url):
    call(base, "/api/model-providers", method="POST", status=201, payload={
        "id": "p102-model", "name": "Phase 102 model", "kind": "openai_compatible", "classification": "standard",
        "locality": "local", "model_id": "stand-in", "base_url": f"{peer_url}/v1", "enabled": True})


def main():
    peer = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=peer.serve_forever, daemon=True).start()
    peer_url = f"http://127.0.0.1:{peer.server_address[1]}"
    binary = test_binary()
    try:
        with TemporaryDirectory() as tmp:
            database = Path(tmp) / "stream.sqlite"
            with launch(binary, database) as base:
                provider(base, peer_url)
                workflows(base, "p102-model")
                live_pieces = live_answer(base)
                secret_never_leaves(base)
                other_shapes_answer_at_the_end(base)
                second_attempt(base)
                caller_hangs_up(base)
            assert sqlite3.connect(database).execute("pragma user_version").fetchone()[0] == 67
            # The same with the model called from a separate worker process: its text
            # crosses to the server through the database and still arrives while it is written.
            apart = Path(tmp) / "apart.sqlite"
            with launch(binary, apart, worker_mode="external") as base:
                provider(base, peer_url)
                workflows(base, "p102-model")
                with launch(binary, apart, command=("worker",), worker_mode="external"):
                    # Text from another process arrives in batches, a little later: fewer
                    # pieces, closer together, and still well before the model is done.
                    apart_pieces = live_answer(base, pieces=3, spread=0.2)
                    secret_never_leaves(base)
    finally:
        peer.shutdown()
    print(json.dumps({"studio_phase102_completion_stream": "passed",
                      "live": live_pieces, "live_separate_worker": apart_pieces}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
