"""Local benchmark of live model text: time to first token, stream completion,
throughput, memory and CPU, with the model text produced by the server's own
workers or by separate worker processes. Uses a local mock model, a fresh
database and an explicit build profile. Numbers describe this machine only."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
import json
import os
from pathlib import Path
import random
import sqlite3
import statistics
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.request import Request, urlopen

from server_harness import launch

SHAPE = {"chunks": 200, "bytes": 40, "delay": 0.005, "first": 0.0}
FIRST = random.Random(11)


class Model(BaseHTTPRequestHandler):
    def log_message(self, format, *args):
        return

    def do_POST(self):
        self.rfile.read(int(self.headers.get("Content-Length", "0")))
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        try:
            # Models differ in how long they take to say their first word.
            time.sleep(FIRST.uniform(0, SHAPE["first"]))
            for index in range(SHAPE["chunks"]):
                text = f"{index:05d}".ljust(SHAPE["bytes"] - 1, "x") + " "
                self.wfile.write(f"data: {json.dumps({'choices': [{'delta': {'content': text}}]})}\n\n".encode())
                self.wfile.flush()
                time.sleep(SHAPE["delay"])
            self.wfile.write(b"data: [DONE]\n\n")
            self.wfile.flush()
        except (BrokenPipeError, ConnectionResetError):
            pass


def call(base, path, payload=None):
    body = None if payload is None else json.dumps(payload).encode()
    headers = {"Content-Type": "application/json"} if body else {}
    with urlopen(Request(base + path, body, headers, method="POST" if body else "GET"), timeout=60) as response:
        data = response.read()
        return json.loads(data) if data else None


def sample(pid):
    status = Path(f"/proc/{pid}/status").read_text().splitlines()
    value = lambda key: next(int(line.split()[1]) for line in status if line.startswith(key))
    fields = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
    return {"rss_kib": value("VmRSS:"), "peak_rss_kib": value("VmHWM:"), "threads": value("Threads:"),
            "ticks": int(fields[11]) + int(fields[12])}


def one_run(base, expected, wait=0.0):
    # Runs that start right when the previous one ended are in step with the
    # server's read cycle; a random pause first (not measured) breaks that.
    time.sleep(wait)
    started = time.perf_counter()
    run_id = call(base, "/api/runs", {"workflow_id": "bench", "input": {}})["run_id"]
    first, received, state, name = None, 0, None, None
    request = Request(f"{base}/api/runs/{run_id}/tokens/stream", headers={"Accept": "text/event-stream"})
    with urlopen(request, timeout=120) as response:
        for raw in response:
            line = raw.decode().rstrip("\n")
            if line.startswith("event:"):
                name = line[6:].strip()
            elif line.startswith("data:") and name:
                data = json.loads(line[5:].strip())
                if name in ("token", "snapshot"):
                    first = first or time.perf_counter()
                    received += len(data.get("delta", data.get("text", "")))
                if name == "end":
                    state = data["state"]
                    break
    ended = time.perf_counter()
    assert state == "succeeded", state
    return {"ttft": ((first or ended) - started) * 1000, "total": (ended - started) * 1000,
            "bytes": received, "whole": received == expected}


def spread(values):
    return {"mean": round(statistics.fmean(values), 2), "median": round(statistics.median(values), 2),
            "p95": round(statistics.quantiles(values, n=20, method="inclusive")[18], 2),
            "p99": round(statistics.quantiles(values, n=100, method="inclusive")[98], 2)}


def measure(args):
    SHAPE.update(chunks=args.chunks, bytes=args.chunk_bytes, delay=args.delay_ms / 1000, first=args.first_chunk_ms / 1000)
    binary = (args.target / args.build / "reddington").resolve()
    if not binary.is_file():
        raise SystemExit(f"build the requested profile first: {binary}")
    mock = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    expected = args.chunks * args.chunk_bytes
    os.environ["REDDINGTON_WORKERS"] = str(args.workers if args.mode == "local" else 1)
    with tempfile.TemporaryDirectory(prefix="reddington-streaming-") as directory, ExitStack() as stack:
        database = Path(directory) / "work.sqlite"
        base, server = stack.enter_context(launch(binary, database, include_pid=True,
                                                  worker_mode="external" if args.mode == "external" else "local"))
        call(base, "/api/model-providers", {
            "id": "bench", "name": "bench", "kind": "openai_compatible", "classification": "standard",
            "locality": "local", "model_id": "bench-model", "base_url": f"http://127.0.0.1:{mock.server_address[1]}/v1",
            "enabled": True})
        call(base, "/api/workflows", {"expected_revision": None, "workflow": {
            "schema_version": 26, "id": "bench", "name": "bench", "permission_mode": "full_access",
            "nodes": [{"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
                      {"id": "ask", "kind": "llm", "model": {"provider_id": "bench", "prompt": "Say hello"}}],
            "edges": [{"from": "start", "from_port": "main", "to": "ask", "to_port": "main"}]}})
        workers = []
        if args.mode == "external":
            for _ in range(args.workers):
                workers.append(stack.enter_context(
                    launch(binary, database, command=("worker",), worker_mode="external", include_pid=True))[1])
        one_run(base, expected)  # warm-up, not measured
        before = {pid: sample(pid) for pid in [server, *workers]}
        started = time.perf_counter()
        with ThreadPoolExecutor(max_workers=args.clients) as pool:
            pauses = random.Random(args.seed)
            waits = [pauses.uniform(0, args.jitter_ms / 1000) for _ in range(args.runs)]
            results = list(pool.map(lambda wait: one_run(base, expected, wait), waits))
        elapsed = time.perf_counter() - started
        after = {pid: sample(pid) for pid in [server, *workers]}
        tick = os.sysconf("SC_CLK_TCK")
        cpu = lambda pids: round(sum(after[pid]["ticks"] - before[pid]["ticks"] for pid in pids) / tick, 2)
        with sqlite3.connect(database) as connection:
            relay_rows = connection.execute("SELECT COUNT(*) FROM run_token_chunks").fetchone()[0]
        report = {
            "build": args.build, "mode": args.mode, "workers": args.workers, "clients": args.clients,
            "runs": args.runs, "start_jitter_ms": args.jitter_ms, "first_chunk_up_to_ms": args.first_chunk_ms, "answer": {"chunks": args.chunks, "bytes": expected, "seconds": round(args.chunks * args.delay_ms / 1000, 2)},
            "time_to_first_token_ms": spread([item["ttft"] for item in results]),
            "stream_completion_ms": spread([item["total"] for item in results]),
            "runs_per_second": round(args.runs / elapsed, 2),
            "preview_bytes_per_second": round(sum(item["bytes"] for item in results) / elapsed),
            "whole_previews": sum(item["whole"] for item in results),
            "server": {"peak_rss_kib": after[server]["peak_rss_kib"], "rss_kib": after[server]["rss_kib"],
                       "rss_kib_before": before[server]["rss_kib"], "threads": after[server]["threads"], "cpu_seconds": cpu([server])},
            "worker_processes": {"peak_rss_kib": max((after[pid]["peak_rss_kib"] for pid in workers), default=0),
                                 "threads": max((after[pid]["threads"] for pid in workers), default=0),
                                 "cpu_seconds": cpu(workers)},
            "relay_rows_in_store": relay_rows,
            "database_bytes": sum(file.stat().st_size for file in database.parent.glob("work.sqlite*")),
        }
    mock.shutdown()
    return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--target", type=Path, default=Path("target"))
    parser.add_argument("--build", choices=("debug", "release"), required=True)
    parser.add_argument("--mode", choices=("local", "external"), default="external")
    parser.add_argument("--workers", type=int, default=2)
    parser.add_argument("--clients", type=int, default=4)
    parser.add_argument("--runs", type=int, default=24)
    parser.add_argument("--chunks", type=int, default=200)
    parser.add_argument("--chunk-bytes", type=int, default=40)
    parser.add_argument("--delay-ms", type=float, default=5)
    parser.add_argument("--jitter-ms", type=float, default=0, help="random pause before each run, to avoid starting in step with the server")
    parser.add_argument("--seed", type=int, default=7)
    parser.add_argument("--first-chunk-ms", type=float, default=0, help="the model waits a random time up to this before its first chunk")
    print(json.dumps(measure(parser.parse_args()), indent=2))
