"""Bounded offline measurements of a pinned model on the memory-search corpus."""

from contextlib import closing, contextmanager
import http.client
import json
import math
import os
from pathlib import Path
import platform
import resource
import signal
import sqlite3
import statistics
import struct
import subprocess
import sys
import tarfile
from tempfile import TemporaryDirectory
from time import monotonic, sleep

from llama_fixture import PIN, port, sha256, wait_ready
from test_memory_semantic_search_contract import CASES, CORPUS, SCHEMA, TEXT_SEARCH, metrics


ARCHIVE = Path("/input/llama.tar.gz")
WEIGHTS = Path("/input/model.gguf")
WEIGHTS_SHA256 = "06507c7b42688469c4e7298b0a1e16deff06caf291cf0a5b278c308249c3e439"
DIMENSION = 1024
CONTEXT = 1024
K = 5
QUERY_PREFIX = "Instruct: Given a search query, retrieve private notes relevant to the query\nQuery:"
CPU_SECONDS = 30
ADDRESS_SPACE_BYTES = 3 * 1024 ** 3


def constrain_peer():
    resource.setrlimit(resource.RLIMIT_AS, (ADDRESS_SPACE_BYTES, ADDRESS_SPACE_BYTES))
    resource.setrlimit(resource.RLIMIT_CPU, (CPU_SECONDS, CPU_SECONDS))
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))


def milliseconds(seconds):
    return round(seconds * 1000, 2)


def cpu_seconds(pid):
    fields = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
    return (int(fields[11]) + int(fields[12])) / os.sysconf("SC_CLK_TCK")


def memory_kib(pid):
    names = {"VmRSS": "rss_kib", "VmHWM": "peak_rss_kib"}
    return {names[key]: int(value.split()[0])
            for key, value in (line.split(":", 1) for line in Path(f"/proc/{pid}/status").read_text().splitlines())
            if key in names}


def request(address, path, payload=None, timeout=5):
    with closing(http.client.HTTPConnection("127.0.0.1", address, timeout=timeout)) as connection:
        if payload is None:
            connection.request("GET", path)
        else:
            connection.request("POST", path, json.dumps(payload), {"Content-Type": "application/json"})
        response = connection.getresponse()
        raw = response.read(65_537)
        if response.status != 200 or len(raw) > 65_536:
            raise ValueError(f"{path} returned unexpected HTTP status or size ({response.status})")
        return json.loads(raw)


def embed(process, address, text, purpose):
    prompt = QUERY_PREFIX + text if purpose == "query" else text
    wall, cpu = monotonic(), cpu_seconds(process.pid)
    response = request(address, "/v1/embeddings", {"input": prompt, "encoding_format": "float"},
                       timeout=5 if purpose == "query" else 20)
    timing = {"wall_ms": milliseconds(monotonic() - wall),
              "peer_cpu_ms": milliseconds(cpu_seconds(process.pid) - cpu)}
    usage = response.get("usage", {})
    if type(usage.get("prompt_tokens")) is int:
        timing["prompt_tokens_reported"] = usage["prompt_tokens"]
    values = response["data"][0]["embedding"]
    if len(response["data"]) != 1 or len(values) != DIMENSION or not all(math.isfinite(v) for v in values):
        raise ValueError("expected one finite embedding of the pinned dimension")
    norm = math.hypot(*values)
    if norm == 0:
        raise ValueError("zero embedding norm")
    normalized = struct.pack(f"<{DIMENSION}f", *(v / norm for v in values))
    return struct.unpack(f"<{DIMENSION}f", normalized), timing | {"raw_norm": round(norm, 6)}


def stop(process):
    if process.poll() is not None:
        return "already_exited"
    os.killpg(process.pid, signal.SIGTERM)
    try:
        process.wait(timeout=1)
        return "sigterm"
    except subprocess.TimeoutExpired:
        os.killpg(process.pid, signal.SIGKILL)
        process.wait(timeout=3)
        return "sigkill"


@contextmanager
def peer(server, work):
    address = port()
    command = [str(server), "-m", str(WEIGHTS), "--host", "127.0.0.1", "--port", str(address),
               "--embedding", "--pooling", "last", "-c", str(CONTEXT), "-b", str(CONTEXT),
               "-ub", str(CONTEXT), "-np", "1", "-ngl", "0", "-t", "1", "-tb", "1",
               "--no-webui", "--no-slots"]
    started = monotonic()
    with (work / "peer.log").open("w+b") as log, subprocess.Popen(
        command, cwd=work, env={"PATH": "/usr/bin:/bin", "HOME": str(work), "LANG": "C.UTF-8"},
        stdin=subprocess.DEVNULL, stdout=log, stderr=log, preexec_fn=constrain_peer, start_new_session=True,
    ) as process:
        try:
            wait_ready(process, address)
            yield process, address, milliseconds(monotonic() - started)
        except BaseException:
            stop(process)
            log.seek(0, os.SEEK_END)
            log.seek(max(0, log.tell() - 1500))
            print(log.read().decode(errors="replace"), file=sys.stderr)
            raise
        finally:
            stop(process)


def compare(process, address, db):
    documents = {}
    document_timings = []
    db.executescript(SCHEMA)
    for profile, key, text, _ in CORPUS:
        db.execute("INSERT INTO profile_memory VALUES (?,?,?,10,NULL,?)", (profile, key, text, key))
        values, timing = embed(process, address, text, "document")
        documents[profile, key] = values
        document_timings.append({"key": key, **timing})
    candidate_keys = [row[0] for row in db.execute(
        "SELECT key FROM profile_memory WHERE profile=? AND (expires_ms IS NULL OR expires_ms>?)", ("alpha", 20)
    )]
    cases = []
    for name, term, _, relevant in CASES:
        ranks, timings = [], []
        for _ in range(3):
            query, timing = embed(process, address, term, "query")
            timings.append(timing)
            scores = [(sum(a * b for a, b in zip(query, documents["alpha", key], strict=True)), key)
                      for key in candidate_keys]
            ranks.append([key for _, key in sorted(scores, key=lambda item: (-item[0], item[1].encode()))[:K]])
        literal = [key for key, _, _ in db.execute(TEXT_SEARCH, ("alpha", "", 20, term, K))]
        cases.append({"case": name, "relevant": sorted(relevant), "literal": literal, "model": ranks[0],
                      "stable_across_three_requests": all(ranking == ranks[0] for ranking in ranks),
                      "literal_metrics": metrics(literal, relevant), "model_metrics": metrics(ranks[0], relevant),
                      "requests": timings})
    return document_timings, cases


def input_boundaries(process, address):
    note = "memory evidence " * 256
    query = " a" * 128
    dense_note = " a" * 2048
    assert len(note.encode()) == len(dense_note.encode()) == 4096 and len(query.encode()) == 256
    _, note_timing = embed(process, address, note, "document")
    _, query_timing = embed(process, address, query, "query")
    tokens = request(address, "/tokenize", {"content": dense_note, "add_special": True})["tokens"]
    if len(tokens) <= CONTEXT:
        raise ValueError("expected the dense fixture to exceed the slot context")
    return {
        "note": {"bytes": 4096, **note_timing},
        "query": {"bytes": 256, **query_timing},
        "dense_note": {"bytes": 4096, "tokenizer_count": len(tokens), "embedding_attempted": False},
    }


def cancel(process, address, work):
    # The pinned runtime serializes /slots with inference, so observe its local start event.
    with (work / "peer.log").open("rb") as log, closing(
        http.client.HTTPConnection("127.0.0.1", address, timeout=5)
    ) as pending:
        log.seek(0, os.SEEK_END)
        pending.request("POST", "/v1/embeddings", json.dumps({"input": " a" * 900}),
                        {"Content-Type": "application/json"})
        deadline = monotonic() + 3
        while monotonic() < deadline:
            if any(b"launch_slot_" in line and b"processing task" in line for line in log):
                break
            sleep(.01)
        else:
            raise TimeoutError("embedding slot was not observed busy")
        start = monotonic()
        rss = memory_kib(process.pid)
        signal_used = stop(process)
        elapsed = milliseconds(monotonic() - start)
        try:
            pending.getresponse()
        except (http.client.RemoteDisconnected, ConnectionResetError):
            pass
        else:
            raise ValueError("cancelled request unexpectedly delivered a response")
    return {"busy_slot_observed": True, "termination": signal_used, "exit_ms": elapsed,
            "returncode": process.returncode, "response_disconnected": True, **rss}


def main():
    interfaces = [line.split(":")[0].strip() for line in Path("/proc/net/dev").read_text().splitlines()[2:]]
    read_only = bool(os.statvfs(WEIGHTS).f_flag & os.ST_RDONLY)
    if interfaces != ["lo"] or Path("/workspace").exists() or not read_only:
        raise ValueError("run this probe through the restricted launcher")
    if (sha256(ARCHIVE) != PIN["llama_archive_sha256"] or sha256(WEIGHTS) != WEIGHTS_SHA256):
        raise ValueError("llama.cpp archive or GGUF does not match the pinned hash")
    with TemporaryDirectory() as directory:
        work = Path(directory)
        with tarfile.open(ARCHIVE, "r:gz") as archive:
            archive.extractall(work, filter="data")
        server = work / "llama-b7966/llama-server"
        with peer(server, work) as (process, address, ready), closing(sqlite3.connect(":memory:")) as db:
            initial_rss = memory_kib(process.pid)
            documents, cases = compare(process, address, db)
            loaded_rss = memory_kib(process.pid)
            boundaries = input_boundaries(process, address)
            cancellation = cancel(process, address, work)
        with peer(server, work) as (process, address, restarted):
            _, recovered = embed(process, address, CASES[0][1], "query")
        query_times = [sample["wall_ms"] for case in cases for sample in case["requests"]]
        print(json.dumps({
            "llama_cpp": PIN["llama_cpp"], "archive_sha256": PIN["llama_archive_sha256"],
            "server_sha256": sha256(server), "gguf_sha256": WEIGHTS_SHA256, "gguf_bytes": WEIGHTS.stat().st_size,
            "python": platform.python_version(), "sqlite": sqlite3.sqlite_version, "machine": platform.machine(),
            "network_interfaces": interfaces, "workspace_mounted": False, "weights_mounted_read_only": read_only,
            "context": CONTEXT, "threads": 1, "slots": 1, "gpu_layers": 0, "pooling": "last",
            "dimension": DIMENSION, "query_prefix": QUERY_PREFIX, "document_prefix": "", "k": K,
            "peer_limits": {"virtual_address_bytes": ADDRESS_SPACE_BYTES, "cpu_seconds": CPU_SECONDS},
            "first_process_ready_ms": ready, "after_cancel_process_ready_ms": restarted,
            "after_cancel_query": recovered, "initial_peer_memory": initial_rss, "peer_memory_after_cases": loaded_rss,
            "query_median_ms": round(statistics.median(query_times), 2), "query_max_ms": max(query_times),
            "input_boundaries": boundaries, "cancellation": cancellation, "document_requests": documents, "cases": cases,
        }, indent=2))


if __name__ == "__main__":
    main()
