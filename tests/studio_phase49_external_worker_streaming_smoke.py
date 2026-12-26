"""A separate `reddington worker` process streams model text to the server's
canvas stream, and cancelling the run still stops the call in flight."""

import json
import os
import sqlite3
import sys
import threading
import time
from http.server import ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.request import Request, urlopen

from server_harness import launch, test_binary
from studio_phase44_streaming_nodes_smoke import SLOW_CHUNKS, STATS, WORDS, Handler, call, flow, nodes, provider, start, tokens

SECRET = "relay-check-value-49"


def llm(model):
    return {"id": "ask", "kind": "llm", "model": {"provider_id": model, "prompt": "Say hello"}}


def watch_then_cancel(base, run_id, seconds):
    """Reads the token stream for `seconds`, cancels the run, then reads to the end."""
    arrivals, text, state, name, cancelled = [], "", None, None, False
    request = Request(f"{base}/api/runs/{run_id}/tokens/stream", headers={"Accept": "text/event-stream"})
    with urlopen(request, timeout=60) as response:
        for raw in response:
            line = raw.decode().rstrip("\n")
            if line.startswith("event:"):
                name = line[6:].strip()
            elif line.startswith("data:") and name:
                data = json.loads(line[5:].strip())
                if name in {"token", "snapshot"}:
                    text += data.get("delta", data.get("text", ""))
                    arrivals.append((time.monotonic(), STATS["slow_chunks"]))
                    if not cancelled and arrivals[-1][0] - arrivals[0][0] >= seconds:
                        call(base, f"/api/runs/{run_id}/cancel", method="POST", payload={})
                        cancelled = True
                if name == "end":
                    state = data["state"]
                    break
    return text, arrivals, state


def rows(database):
    with sqlite3.connect(database) as connection:
        return connection.execute("SELECT kind, COUNT(*), COALESCE(SUM(LENGTH(text)), 0) FROM run_token_chunks GROUP BY kind").fetchall()


def main():
    mock = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    mock_base = f"http://127.0.0.1:{mock.server_address[1]}"
    os.environ["P49_MODEL_KEY"] = SECRET
    binary = test_binary()
    try:
        with TemporaryDirectory() as tmp:
            database = Path(tmp) / "phase49.sqlite"
            with launch(binary, database, worker_mode="external") as base:
                call(base, "/api/model-providers", method="POST", status=201, payload={
                    "id": "p49-fast", "name": "p49-fast", "kind": "openai_compatible", "classification": "standard",
                    "locality": "local", "model_id": "fast-model", "base_url": f"{mock_base}/v1", "enabled": True,
                    "api_key_env": "P49_MODEL_KEY"})
                provider(base, "p49-slow", "slow-model", mock_base, classification="abliterated")
                kinds = {"llm": llm("p49-fast"), "agent": nodes("p49-fast")["agent"], "crew": nodes("p49-fast")["crew"]}
                for kind, node in kinds.items():
                    call(base, "/api/workflows", method="POST", status=201, payload=flow(f"p49-{kind}", node))
                call(base, "/api/workflows", method="POST", status=201, payload=flow("p49-slow", llm("p49-slow")))

                # With no worker the run waits: the server itself executes nothing in this mode.
                waiting = start(base, "p49-llm")
                time.sleep(1.0)
                assert call(base, f"/api/runs/{waiting}")["state"] == "queued"

                with launch(binary, database, command=("worker",), worker_mode="external"):
                    text, times, state = tokens(base, waiting)
                    assert state == "succeeded", (state, call(base, f"/api/runs/{waiting}"))
                    assert text.get("ask") == "".join(WORDS), text

                    # Nodes with their own model logic relay their text the same way.
                    for kind, expected in (("agent", 1), ("crew", 2)):
                        run_id = start(base, f"p49-{kind}")
                        text, times, state = tokens(base, run_id)
                        assert state == "succeeded", (kind, state, call(base, f"/api/runs/{run_id}"))
                        node_id = kinds[kind]["id"]
                        assert text.get(node_id, "").count("".join(WORDS)) == expected, (kind, text)
                        assert "▸ p49-fast · fast-model" in text[node_id], text

                    # A slow call: text reaches the server while the model is still answering,
                    # in several batches, and cancelling stops the call in the worker process.
                    slow = start(base, "p49-slow")
                    text, arrivals, state = watch_then_cancel(base, slow, seconds=1.5)
                    assert state == "cancelled", (state, call(base, f"/api/runs/{slow}"))
                    assert len(arrivals) >= 4 and arrivals[-1][0] - arrivals[0][0] >= 1.0, arrivals
                    assert arrivals[0][1] < SLOW_CHUNKS // 4, ("the first text came after most of the answer", arrivals[0])
                    assert text.startswith("tok0 tok1 tok2 "), text[:60]
                    deadline = time.monotonic() + 10
                    while not STATS["aborted"] and time.monotonic() < deadline:
                        time.sleep(0.1)
                    assert STATS["aborted"] == 1, STATS
                    assert STATS["slow_chunks"] < SLOW_CHUNKS // 2, STATS

                    # A run started after the cancel streams as before.
                    text, times, state = tokens(base, start(base, "p49-llm"))
                    assert state == "succeeded" and text.get("ask") == "".join(WORDS), (state, text)

            # The relay rows are short-lived text batches: far fewer rows than tokens, and no credential.
            relayed = {kind: (count, size) for kind, count, size in rows(database)}
            # The cancelled node ends with `done` or, when the worker dropped the step first, `abandon`.
            assert set(relayed) >= {"begin", "delta", "done"}, relayed
            assert relayed["begin"][0] == 5, relayed
            assert relayed["done"][0] + relayed.get("abandon", (0, 0))[0] >= 5, relayed
            assert relayed["delta"][0] < 80, relayed
            blob = b"".join(path.read_bytes() for path in Path(tmp).glob("phase49.sqlite*"))
            assert SECRET.encode() not in blob, "the provider key reached SQLite"
            with sqlite3.connect(database) as connection:
                version = connection.execute("PRAGMA user_version").fetchone()[0]
                assert version == 61, version

            # A server that runs its own workers writes nothing to the relay.
            local = Path(tmp) / "local.sqlite"
            with launch(binary, local) as base:
                provider(base, "p49-fast", "fast-model", mock_base)
                call(base, "/api/workflows", method="POST", status=201, payload=flow("p49-llm", llm("p49-fast")))
                text, times, state = tokens(base, start(base, "p49-llm"))
                assert state == "succeeded" and text.get("ask") == "".join(WORDS), (state, text)
            assert rows(local) == [], rows(local)
    finally:
        mock.shutdown()
        os.environ.pop("P49_MODEL_KEY", None)
    print(json.dumps({"studio_phase49_external_worker_streaming": "passed"}))


if __name__ == "__main__":
    sys.exit(main())
