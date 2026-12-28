"""A published workflow's own endpoint and a webhook answer while the model writes.

`POST /api/run/{slug}` with `Accept: text/event-stream`, and a webhook whose
trigger says `response_mode: "stream"`, answer with server-sent events: `run`
when the run is queued, `text` for each piece of the answer, then `done` with
what a caller who waits for the whole answer reads, or `error`. The `text`
events together are the answer as text. A workflow that ends in one model node
sends them while the model writes, whole words only and redacted as the stored
answer is; every other workflow sends its answer in one piece when the run ends.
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
from studio_phase102_completion_stream_smoke import FIRST, PAUSE, REPLY, SECOND, SECRET, Model
from studio_phase60_stop_and_respond_smoke import call, chain, fired, publish, save, wait_run
from studio_phase76_webhook_options_smoke import post

CHECKS = 0
HOOK_SECRET = "phase169-hook-secret-0123456789"
REPLAYED = "idempotent-replayed"


def check(condition, detail=None):
    global CHECKS
    assert condition, detail
    CHECKS += 1


def events(base, path, payload, headers=None, leave_after=None):
    """Posts and reads the answer. For a stream: `(seconds since the request, event, data)`
    triples. `leave_after` hangs up once that many `text` events came."""
    target = urlparse(base)
    connection = http.client.HTTPConnection(target.hostname, target.port, timeout=60)
    began = time.monotonic()
    try:
        connection.request("POST", path, json.dumps(payload).encode(),
                           {"Content-Type": "application/json", **(headers or {})})
        response = connection.getresponse()
        answered = {name.lower(): value for name, value in response.getheaders()}
        if not answered.get("content-type", "").startswith("text/event-stream"):
            raw = response.read()
            try:
                body = json.loads(raw)
            except ValueError:
                body = raw.decode(errors="replace")
            return {"status": response.status, "headers": answered, "json": body, "events": None}
        seen, name, texts = [], None, 0
        while True:
            line = response.readline()
            if not line:
                break
            line = line.decode().rstrip("\n")
            if line.startswith("event: "):
                name = line[len("event: "):]
            elif line.startswith("data: "):
                seen.append((time.monotonic() - began, name, json.loads(line[len("data: "):])))
                texts += name == "text"
                name = None
                if leave_after is not None and texts >= leave_after:
                    break
        return {"status": response.status, "headers": answered, "json": None, "events": seen}
    finally:
        connection.close()


STREAM = {"Accept": "text/event-stream"}


def run_stream(base, slug, prompt, headers=None, **more):
    return events(base, f"/api/run/{slug}", {"prompt": prompt}, {**STREAM, **(headers or {})}, **more)


def hook_stream(base, path, prompt, headers=None, **more):
    return events(base, f"/api/webhooks/{path}", {"prompt": prompt}, headers, **more)


def parts(answer):
    """The first event, the text events and the last event of a stream."""
    seen = answer["events"]
    check(answer["status"] == 200 and seen is not None, answer)
    check(seen[0][1] == "run", seen[0])
    check(all(name == "text" for _, name, _ in seen[1:-1]), seen)
    check(seen[-1][1] in {"done", "error"}, seen[-1])
    return seen[0][2], [(at, data["text"]) for at, name, data in seen[1:-1]], seen[-1]


def written_live(texts, ended, pieces=6, spread=0.4):
    """The words came while the model wrote them, and each piece ends where a word ends."""
    check("".join(piece for _, piece in texts) == REPLY, texts)
    check(len(texts) >= pieces, texts)
    took = PAUSE * len(REPLY.split(" "))
    check(texts[-1][0] - texts[0][0] >= took * spread, (texts[0][0], texts[-1][0], took))
    check(ended - texts[0][0] >= took * spread, (texts[0][0], ended, took))
    so_far = ""
    for _, piece in texts:
        so_far += piece
        check(REPLY.startswith(so_far) and (so_far == REPLY or REPLY[len(so_far)] == " "), (so_far, piece))


def is_text_of(text, output):
    """The text events together are the answer as text: a text as it is, anything else as JSON."""
    return text == output if isinstance(output, str) else json.loads(text) == output


def invocations(base, slug):
    return next(app for app in call(base, "/api/published") if app["slug"] == slug)["invocation_count"]


def whole(base, slug, prompt, headers=None):
    answer = events(base, f"/api/run/{slug}", {"prompt": prompt}, headers)
    check(answer["status"] == 200 and answer["events"] is None, answer)
    return answer["json"]


def the_run_endpoint_streams(base, pieces=6, spread=0.4):
    before = invocations(base, "p169-live")
    opened, texts, (ended, last, done) = parts(run_stream(base, "p169-live", "Say it slowly."))
    check(set(opened) == {"run_id", "slug"} and opened["slug"] == "p169-live", opened)
    written_live(texts, ended, pieces, spread)
    check(last == "done", (last, done))
    # `done` is what a caller who did not ask for a stream reads.
    check(set(done) == {"ok", "slug", "run_id", "status", "output", "duration_ms"}, done)
    check(done["ok"] is True and done["status"] == "succeeded" and done["output"] == REPLY, done)
    check(done["run_id"] == opened["run_id"] and done["slug"] == "p169-live", done)
    run = call(base, f"/api/runs/{opened['run_id']}")
    check(run["state"] == "succeeded" and run["output"]["ask"]["reply"] == REPLY, run["output"])
    check(invocations(base, "p169-live") == before + 1, invocations(base, "p169-live"))
    plain = whole(base, "p169-live", "Say it slowly.")
    check({key: plain[key] for key in ("ok", "slug", "status", "output")}
          == {key: done[key] for key in ("ok", "slug", "status", "output")}, plain)
    return {"pieces": len(texts), "first_s": round(texts[0][0], 2), "last_s": round(texts[-1][0], 2)}


def who_gets_a_stream(base):
    """Only a caller that names the event stream among what it accepts."""
    for accept in ("application/json, text/event-stream;q=0.9", "TEXT/EVENT-STREAM", " text/event-stream "):
        answer = events(base, "/api/run/p169-shaped", {"prompt": "Say it slowly."}, {"Accept": accept})
        check(answer["events"] is not None and answer["events"][-1][1] == "done", (accept, answer))
    for accept in (None, "*/*", "application/json", "text/*", "text/event-streams", "x-text/event-stream"):
        answer = events(base, "/api/run/p169-shaped", {"prompt": "Say it slowly."},
                        {"Accept": accept} if accept else None)
        check(answer["events"] is None and answer["status"] == 200 and answer["json"]["ok"] is True, (accept, answer))
        check(answer["headers"]["content-type"].startswith("application/json"), answer["headers"])


def a_secret_never_leaves(base, send):
    stored = whole(base, "p169-live", "LEAK it")["output"]
    check(SECRET not in stored and "abc.def.ghi" not in stored and stored.count("[redacted]") >= 2, stored)
    for _ in range(2):
        answer = send("LEAK it")
        _, texts, (_, last, _) = parts(answer)
        check(last == "done", answer["events"][-1])
        everything = json.dumps([data for _, _, data in answer["events"]])
        for part in (SECRET, "sk-live", "0011223344", "abc.def.ghi", "abc.def"):
            check(part not in everything, (part, everything))
        check("".join(piece for _, piece in texts) == stored, texts)


def other_shapes_answer_at_the_end(base):
    for slug in ("p169-shaped", "p169-field", "p169-branch"):
        expected = whole(base, slug, "Say it slowly.")["output"]
        opened, texts, (ended, last, done) = parts(run_stream(base, slug, "Say it slowly."))
        check(last == "done" and done["output"] == expected, (slug, done, expected))
        check(len(texts) == 1 and is_text_of(texts[0][1], expected), (slug, texts, expected))
        check(ended - texts[0][0] < PAUSE, (slug, texts, ended))
        check(texts[0][0] >= PAUSE * len(REPLY.split(" ")) * 0.8, (slug, texts))
    # A workflow with no model at all: the same events, at once.
    opened, texts, (_, last, done) = parts(run_stream(base, "p169-plain", "anything"))
    check(last == "done" and done["ok"] is True, done)
    check(is_text_of("".join(piece for _, piece in texts), done["output"]), (texts, done))


def no_answer_is_an_error(base):
    before = invocations(base, "p169-live")
    answer = run_stream(base, "p169-live", "BROKEN")
    opened, texts, (_, last, failed) = parts(answer)
    check(last == "error" and texts == [], answer["events"])
    check(failed["error"]["code"] == "run_failed" and failed["run_id"] == opened["run_id"], failed)
    check(failed["slug"] == "p169-live" and "ended in" in failed["error"]["message"], failed)
    check(not any(name == "done" for _, name, _ in answer["events"]), answer["events"])
    check(invocations(base, "p169-live") == before + 1, invocations(base, "p169-live"))
    # A second attempt that says something else: sent words are not taken back, and
    # the stream never says `done` over them.
    answer = run_stream(base, "p169-retry", "DRIFT please")
    opened, texts, (_, last, failed) = parts(answer)
    check(last == "error" and failed["error"]["code"] == "answer_changed", answer["events"][-1])
    sent = "".join(piece for _, piece in texts)
    check(sent and FIRST.startswith(sent) and not SECOND.startswith(sent), sent)
    run = wait_run(base, opened["run_id"])
    check(run["state"] == "succeeded" and run["output"]["ask"]["reply"].strip() == SECOND, run["output"])
    # A second attempt that says the same from the start goes on to `done`.
    _, texts, (_, last, done) = parts(run_stream(base, "p169-retry", "FLAKY please"))
    check(last == "done" and "".join(piece for _, piece in texts) == REPLY == done["output"], (texts, done))


def not_admitted_is_refused_as_json(base):
    for slug, status in (("p169-missing", 404), ("p169-off", 404)):
        answer = run_stream(base, slug, "Say it slowly.")
        check(answer["status"] == status and answer["events"] is None, answer)
        check(answer["headers"]["content-type"].startswith("application/json"), answer["headers"])
    answer = run_stream(base, "p169-keyed", "Say it slowly.")
    check(answer["status"] == 401 and answer["events"] is None, answer)
    answer = run_stream(base, "p169-keyed", "Say it slowly.", {"Authorization": "Bearer not-the-key"})
    check(answer["status"] == 401 and answer["events"] is None, answer)
    answer = run_stream(base, "p169-keyed", "Say it slowly.", {"Authorization": "Bearer " + os.environ["P169_APP_KEY"]})
    check(answer["events"] is not None and answer["events"][-1][1] == "done", answer)
    check(os.environ["P169_APP_KEY"] not in json.dumps([data for _, _, data in answer["events"]]), answer)
    answer = run_stream(base, "p169-live", "Say it slowly.", {"Idempotency-Key": "has space"})
    check(answer["status"] in {400, 422} and answer["events"] is None, answer)


def a_request_sent_again_streams_the_first_run(base):
    key = {"Idempotency-Key": "p169-once"}
    before = invocations(base, "p169-live")
    first = run_stream(base, "p169-live", "Say it slowly.", key)
    opened, texts, (ended, last, done) = parts(first)
    check(REPLAYED not in first["headers"] and last == "done", first["headers"])
    again = run_stream(base, "p169-live", "Say it slowly.", key)
    opened_again, texts_again, (_, last_again, done_again) = parts(again)
    check(again["headers"].get(REPLAYED) == "true", again["headers"])
    check(opened_again == opened and last_again == "done", (opened, opened_again))
    check(done_again["run_id"] == done["run_id"] and done_again["output"] == REPLY, done_again)
    # Nothing is written a second time: the answer of the first run, in one piece.
    check(len(texts_again) == 1 and texts_again[0][1] == REPLY, texts_again)
    check(texts_again[0][0] < PAUSE * 3, texts_again)
    # The same key answers a caller who asks for the whole object, too.
    plain = whole(base, "p169-live", "Say it slowly.", key)
    check(plain["run_id"] == done["run_id"], plain)
    other = run_stream(base, "p169-live", "Something else.", key)
    check(other["status"] == 409 and other["events"] is None, other)
    check(invocations(base, "p169-live") == before + 3, (before, invocations(base, "p169-live")))


def a_caller_who_hangs_up(base):
    before = invocations(base, "p169-live")
    answer = run_stream(base, "p169-live", "Say it slowly.", leave_after=2)
    run = wait_run(base, answer["events"][0][2]["run_id"])
    check(run["state"] == "succeeded" and run["output"]["ask"]["reply"] == REPLY, run)
    deadline = time.time() + 10
    while invocations(base, "p169-live") == before and time.time() < deadline:
        time.sleep(0.05)
    check(invocations(base, "p169-live") == before + 1, (before, invocations(base, "p169-live")))


def the_webhook_streams(base, hooks, pieces=6, spread=0.4):
    answer = hook_stream(base, "p169-hook", "Say it slowly.")
    check(answer["headers"]["content-type"].startswith("text/event-stream"), answer["headers"])
    opened, texts, (ended, last, done) = parts(answer)
    check(set(opened) == {"run_id", "registration_id"} and opened["registration_id"] == hooks["live"]["id"], opened)
    written_live(texts, ended, pieces, spread)
    # `done` is the summary a webhook answers with when it names no mode.
    check(last == "done", (last, done))
    check(set(done) == {"ok", "run_id", "status", "outputs", "duration_ms", "registration_id", "trigger_type"}, done)
    check(done["ok"] is True and done["run_id"] == opened["run_id"] and done["trigger_type"] == "webhook", done)
    check(done["outputs"] == REPLY, done["outputs"])
    run = call(base, f"/api/runs/{opened['run_id']}")
    check(run["state"] == "succeeded" and run["output"]["ask"]["reply"] == REPLY, run["output"])
    return {"pieces": len(texts), "first_s": round(texts[0][0], 2), "last_s": round(texts[-1][0], 2)}


def the_webhook_keeps_its_history(base, hooks):
    made = len(call(base, f"/api/triggers/{hooks['live']['id']}/events"))
    opened, _, (_, last, failed) = parts(hook_stream(base, "p169-hook", "BROKEN"))
    check(last == "error" and failed["error"]["code"] == "run_failed" and failed["run_id"] == opened["run_id"], failed)
    history = fired(base, hooks["live"], made + 1)
    newest = max(history, key=lambda item: item.get("created_at", 0))
    check(newest["status"] == "failed" and newest["run_id"] == opened["run_id"], newest)
    # A caller who hangs up: the run ends and the trigger's history still records it.
    answer = hook_stream(base, "p169-hook", "Say it slowly.", leave_after=2)
    run_id = answer["events"][0][2]["run_id"]
    check(wait_run(base, run_id)["state"] == "succeeded", run_id)
    deadline = time.time() + 15
    while time.time() < deadline:
        history = call(base, f"/api/triggers/{hooks['live']['id']}/events")
        if any(item["run_id"] == run_id and item["status"] == "succeeded" for item in history):
            break
        time.sleep(0.1)
    check(any(item["run_id"] == run_id and item["status"] == "succeeded" for item in history), history)
    # A workflow that does not end in a model node: its answer in one piece, then the summary.
    opened, texts, (ended, last, done) = parts(hook_stream(base, "p169-hook-shaped", "Say it slowly."))
    check(last == "done" and done["ok"] is True and len(texts) == 1, (texts, done))
    check(ended - texts[0][0] < PAUSE and is_text_of(texts[0][1], done["outputs"]), (texts, done))
    check(call(base, f"/api/runs/{opened['run_id']}")["output"]["shape"]["checked"] is True, opened)


def a_webhook_call_not_let_in_is_refused_as_json(base):
    answer = hook_stream(base, "p169-hook-locked", "Say it slowly.")
    check(answer["status"] == 401 and answer["events"] is None, answer)
    answer = hook_stream(base, "p169-hook-locked", "Say it slowly.", {"X-Reddington-Secret": "wrong"})
    check(answer["status"] == 401 and answer["events"] is None, answer)
    answer = hook_stream(base, "p169-hook-locked", "Say it slowly.", {"X-Reddington-Secret": HOOK_SECRET})
    check(answer["events"] is not None and answer["events"][-1][1] == "done", answer)
    check(HOOK_SECRET not in json.dumps([data for _, _, data in answer["events"]]), answer)
    answer = hook_stream(base, "p169-hook-nowhere", "Say it slowly.")
    check(answer["status"] == 404 and answer["events"] is None, answer)
    # The other modes answer as they did.
    answer = hook_stream(base, "p169-hook-classic", "Say it slowly.", STREAM)
    check(answer["events"] is None and answer["status"] == 200 and answer["json"]["ok"] is True, answer)


def the_mode_is_a_document_setting(base, provider):
    ask = {"id": "ask", "kind": "llm", "model": {"provider_id": provider, "prompt": "{{input.prompt}}"}}
    status, body = post(base, "/api/workflows", {"expected_revision": None, "workflow": chain(
        "p169-old", [ask], schema=28, trigger={"trigger_type": "webhook", "path": "p169-old", "response_mode": "stream"})})
    check(status == 400 and "trigger response_mode requires workflow schema_version 29" in body, (status, body))
    for trigger in ({"trigger_type": "webhook", "path": "p169-bad", "response_mode": "streaming"},
                    {"trigger_type": "webhook", "path": "p169-bad", "response_mode": "Stream"}):
        status, body = post(base, "/api/workflows", {"expected_revision": None,
                                                    "workflow": chain("p169-bad", [ask], schema=30, trigger=trigger)})
        check(status in {400, 422}, (trigger, status, body))
    stored = call(base, "/api/workflows/p169-hook")["workflow"]
    check(stored["nodes"][0]["trigger"]["response_mode"] == "stream", stored["nodes"][0])
    exported = call(base, "/api/workflows/p169-hook/export")
    check('"response_mode": "stream"' in json.dumps(exported), exported)


def workflows(base, provider):
    ask = {"id": "ask", "kind": "llm", "retry": {"max_retries": 0, "backoff_ms": 10},
           "model": {"provider_id": provider, "prompt": "{{input.prompt}}"}}
    shape = {"id": "shape", "kind": "set", "fields": {"checked": True}}
    shapes = {
        "p169-live": [ask],
        "p169-shaped": [ask, shape],
        "p169-field": [{**ask, "model": {**ask["model"], "output_field": "text"}}],
        "p169-branch": [{**ask, "on_error": "continue"}],
        "p169-retry": [{**ask, "retry": {"max_retries": 1, "backoff_ms": 10}}],
        "p169-plain": [shape],
        "p169-off": [ask],
        "p169-keyed": [shape],
    }
    for slug, nodes in shapes.items():
        save(base, chain(slug, nodes))
        draft = {"slug": slug, "title": slug, "mode": "chat"}
        if slug == "p169-keyed":
            draft["auth_env_var"] = "P169_APP_KEY"
        call(base, f"/api/workflows/{slug}/publish", method="POST", status=201, payload=draft)
    call(base, "/api/workflows/p169-off/publish", method="DELETE", status=204)
    # A webhook's JSON body is the run's input, as a published request's is.
    hooked = ask

    def hook(name, nodes, mode="stream", **more):
        trigger = {"trigger_type": "webhook", "path": name, "method": "POST", **more}
        if mode:
            trigger["response_mode"] = mode
        return publish(base, chain(name, nodes, schema=30, trigger=trigger))

    return {
        "live": hook("p169-hook", [hooked]),
        "shaped": hook("p169-hook-shaped", [hooked, shape]),
        "locked": hook("p169-hook-locked", [shape], secret_env="P169_HOOK_SECRET"),
        "classic": hook("p169-hook-classic", [shape], mode=None),
    }


def provider(base, peer_url):
    call(base, "/api/model-providers", method="POST", status=201, payload={
        "id": "p169-model", "name": "Phase 169 model", "kind": "openai_compatible", "classification": "standard",
        "locality": "local", "model_id": "stand-in", "base_url": f"{peer_url}/v1", "enabled": True})


def main():
    peer = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=peer.serve_forever, daemon=True).start()
    peer_url = f"http://127.0.0.1:{peer.server_address[1]}"
    # Made at run time: no key-shaped text is kept in the repository.
    os.environ["P169_APP_KEY"] = "app-" + os.urandom(12).hex()
    os.environ["P169_HOOK_SECRET"] = HOOK_SECRET
    binary = test_binary()
    try:
        with TemporaryDirectory() as tmp:
            database = Path(tmp) / "stream.sqlite"
            with launch(binary, database) as base:
                provider(base, peer_url)
                hooks = workflows(base, "p169-model")
                live = the_run_endpoint_streams(base)
                who_gets_a_stream(base)
                a_secret_never_leaves(base, lambda prompt: run_stream(base, "p169-live", prompt))
                other_shapes_answer_at_the_end(base)
                no_answer_is_an_error(base)
                not_admitted_is_refused_as_json(base)
                a_request_sent_again_streams_the_first_run(base)
                a_caller_who_hangs_up(base)
                hook_live = the_webhook_streams(base, hooks)
                a_secret_never_leaves(base, lambda prompt: hook_stream(base, "p169-hook", prompt))
                the_webhook_keeps_its_history(base, hooks)
                a_webhook_call_not_let_in_is_refused_as_json(base)
                the_mode_is_a_document_setting(base, "p169-model")
                # The wait for a reader that does not read is in force, and none of the
                # streams above was ended by it: not those read to the end, and not those
                # whose caller hung up.
                protection = call(base, "/api/system/health")["protection"]
                check(protection["limits"]["stream_reader_wait_secs"] == 30, protection["limits"])
                check(protection["counters"]["streams_stalled"] == 0, protection["counters"])
            check(sqlite3.connect(database).execute("pragma user_version").fetchone()[0] == 73)
            for name in ("stream.sqlite", "stream.sqlite-wal"):
                stored = (Path(tmp) / name).read_bytes() if (Path(tmp) / name).exists() else b""
                check(os.environ["P169_APP_KEY"].encode() not in stored and HOOK_SECRET.encode() not in stored, name)
            # The model called from a separate worker process: its text crosses to the
            # server through the database and still arrives while it is written.
            apart = Path(tmp) / "apart.sqlite"
            with launch(binary, apart, worker_mode="external") as base:
                provider(base, peer_url)
                hooks = workflows(base, "p169-model")
                with launch(binary, apart, command=("worker",), worker_mode="external"):
                    apart_live = the_run_endpoint_streams(base, pieces=3, spread=0.2)
                    apart_hook = the_webhook_streams(base, hooks, pieces=3, spread=0.2)
    finally:
        peer.shutdown()
    print(json.dumps({"studio_phase169_published_stream": "passed", "checks": CHECKS,
                      "run_endpoint": live, "webhook": hook_live,
                      "run_endpoint_separate_worker": apart_live, "webhook_separate_worker": apart_hook}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
