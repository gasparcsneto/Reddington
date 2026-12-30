"""Bounded ordered HTTP item reads under the actual worker and cancellation API."""

from http.server import ThreadingHTTPServer
import json
from pathlib import Path
from tempfile import TemporaryDirectory
from threading import Thread
import time

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, run_to_end, save, step
from studio_phase211_http_item_read_smoke import Site, workflow


def graph(key, url, timeout):
    flow = workflow(key, url)
    node = flow["nodes"][1]
    del node["execute_once"]
    node["http"]["timeout_ms"] = timeout
    node["retry"] = {"max_retries": 0, "backoff_ms": 0}
    return flow


def items(*slugs):
    return {"items": [{"slug": slug} for slug in slugs]}


def exercise(base, site):
    url = f"http://127.0.0.1:{site.server_address[1]}"
    save(base, graph("http-items-order", url, 2000))
    ordered = run_to_end(base, "http-items-order", items("first", "second", "third"))
    assert ordered["state"] == "succeeded", ordered
    assert site.seen == ["/first", "/second", "/third"], site.seen
    result = ordered["output"]["read"]["items"]
    assert [item["json"]["body_json_or_text"]["path"] for item in result] == site.seen
    assert [item["paired"] for item in result] == [
        [{"node": "start", "port": "main", "index": index}] for index in range(3)
    ]

    site.body_sizes = {path: 25_000 for path in ("/size-one", "/size-two", "/size-three")}
    before = len(site.seen)
    save(base, graph("http-items-size", url, 2000))
    oversized = run_to_end(base, "http-items-size", items("size-one", "size-two", "size-three", "size-four"))
    failure = step(oversized, "read")["failure"]
    assert oversized["state"] == "dead_letter" and "64 KiB batch output limit" in failure, (failure, site.seen)
    assert site.seen[before:] == ["/size-one", "/size-two", "/size-three"], site.seen

    site.delays = {"/time-one": 0.15, "/time-two": 0.55}
    before = len(site.seen)
    save(base, graph("http-items-timeout", url, 600))
    timed = run_to_end(base, "http-items-timeout", items("time-one", "time-two", "time-three"))
    assert timed["state"] == "dead_letter" and "HTTP item batch timeout" in step(timed, "read")["failure"], timed
    assert site.seen[before:] == ["/time-one", "/time-two"], site.seen

    site.delays = {"/cancel-first": 0.75}
    before = len(site.seen)
    save(base, graph("http-items-cancel", url, 2500))
    run = call(base, "/api/runs", method="POST", status=202, payload={
        "workflow_id": "http-items-cancel", "input": items("cancel-first", "cancel-second"),
    })["run_id"]
    deadline = time.monotonic() + 5
    while len(site.seen) == before and time.monotonic() < deadline:
        time.sleep(0.02)
    assert site.seen[before:] == ["/cancel-first"], site.seen
    cancelled = call(base, f"/api/runs/{run}/cancel", method="POST", payload={})
    assert cancelled["state"] == "cancelled", cancelled
    time.sleep(0.85)
    assert site.seen[before:] == ["/cancel-first"], site.seen
    assert call(base, f"/api/runs/{run}")["state"] == "cancelled"


if __name__ == "__main__":
    with TemporaryDirectory() as folder, ThreadingHTTPServer(("127.0.0.1", 0), Site) as site:
        site.seen = []
        worker = Thread(target=site.serve_forever, daemon=True)
        worker.start()
        try:
            with launch(test_binary(), Path(folder) / "http-batches.sqlite") as base:
                exercise(base, site)
        finally:
            site.shutdown()
            worker.join(timeout=3)
    print(json.dumps({"studio_phase212_http_batch": "passed"}))
