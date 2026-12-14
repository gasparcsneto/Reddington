"""Run queue and fault probes against the private Continuity 002 n8n fixture."""

from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from http.cookiejar import CookieJar
import json
import math
import os
from pathlib import Path
import re
import secrets
import time
from urllib.error import HTTPError
from urllib.request import HTTPCookieProcessor, ProxyHandler, Request, build_opener

from fixtures import queue_workflow
from lab import PORTS, docker, name, process, start, wait_for

BASE = f"http://127.0.0.1:{PORTS['main']}"
REPORT = Path("/tmp/reddington-c2-queue-results.json")
WORKERS = ("w1", "w2")
STARTED = re.compile(r"Worker started execution (\d+) \(job (\d+)\)")
HOOK = "/webhook/reddington-c2-queue"
AGENT = {"content-type": "application/json"}


def request(path, data=None, client=None, timeout=25):
    opener = client or build_opener(ProxyHandler({}))
    message = Request(BASE + path, json.dumps(data).encode() if data is not None else None, AGENT)
    try:
        with opener.open(message, timeout=timeout) as response:
            return response.status, json.loads(response.read())
    except HTTPError as error:
        return error.code, {}
    except OSError:
        return 0, {}


def setup():
    client = build_opener(ProxyHandler({}), HTTPCookieProcessor(CookieJar()))
    file = Path("/tmp/reddington-c2-main-password")
    email = "c2-fixture@example.invalid"
    if file.exists():
        status, _ = request("/rest/login", {"emailOrLdapLoginId":email,
                                           "password":file.read_text()}, client)
    else:
        password = secrets.token_hex(14) + "a1Z!"
        status, _ = request("/rest/owner/setup", {"email":email, "firstName":"Audit",
                                                 "lastName":"Fixture", "password":password}, client)
        if status == 200:
            file.write_text(password)
    assert status == 200, f"Fixture owner HTTP {status}"
    status, existing = request("/rest/workflows", client=client)
    if status == 200:
        for info in existing.get("data", []):
            if info["name"] == "C2 Queue" and info.get("active"):
                return info["id"]
    status, result = request("/rest/workflows", queue_workflow(), client)
    assert status in (200, 201), f"Create fixture HTTP {status}"
    info = result["data"]
    status, _ = request(f"/rest/workflows/{info['id']}/activate",
                        {"versionId":info["versionId"],"expectedChecksum":info["checksum"]}, client)
    assert status == 200, f"Publish fixture HTTP {status}"
    return info["id"]


def hook(key, hold=0, retry=0):
    before = time.perf_counter()
    status, body = request(HOOK, {"key":key, "hold":hold, "retry":retry})
    if isinstance(body, list):
        body = body[0] if body else {}
    return {"http":status, "latency_ms":round((time.perf_counter()-before)*1000, 2),
            "returned_expected_key":body.get("key") == key,
            "duplicate":body.get("duplicate"), "attempt":body.get("attempt")}


def sink():
    result = docker("exec", name("sink"), "node", "-e",
                    'fetch("http://127.0.0.1:8787/state").then(r=>r.text()).then(console.log)')
    return json.loads(result.stdout)


def starts():
    return {worker: STARTED.findall(process(worker, "log")) for worker in WORKERS}


def counters(workflow_id):
    assert re.fullmatch(r"[A-Za-z0-9_-]+", workflow_id)
    query = (f"""SELECT status, count(*) FROM execution_entity """
             f"""WHERE "workflowId" = '{workflow_id}' GROUP BY status ORDER BY status""")
    rows = docker("exec", name("pg"), "psql", "-At", "-U", "postgres", "-d", "n8n",
                  "-c", query).stdout.strip()
    return {key:int(value) for key,value in (line.split("|") for line in rows.splitlines())}


def percentile(values, fraction):
    return sorted(values)[math.ceil(len(values) * fraction) - 1]


def load_sample(prefix, total, parallel):
    pre = starts()
    before = time.perf_counter()
    with ThreadPoolExecutor(max_workers=parallel) as clients:
        values = list(clients.map(lambda i: hook(f"{prefix}-{i}", hold=70), range(total)))
    elapsed = time.perf_counter() - before
    times = [r["latency_ms"] for r in values if r["http"] == 200 and r["returned_expected_key"]]
    post = starts()
    return {"calls":total,"clients":parallel,"http_statuses":dict(Counter(r["http"] for r in values)),
            "valid":len(times),"throughput_per_sec":round(len(times)/elapsed,2),
            "p50_ms":percentile(times,.50) if times else None,
            "p95_ms":percentile(times,.95) if times else None,
            "worker_starts":{w:len(post[w])-len(pre[w]) for w in WORKERS}}


def worker_crash(prefix):
    key = prefix + "-crash"
    before = starts()
    with ThreadPoolExecutor(max_workers=1) as client:
        pending = client.submit(hook, key, 14000)
        wait_for(lambda: key in sink()["effects"], "Fixture had no effect before crash", seconds=12)
        current = starts()
        active = [w for w in WORKERS if len(current[w]) > len(before[w])]
        assert len(active) == 1, f"Expected one active worker, found {active}"
        victim = active[0]
        execution_id, job_id = current[victim][-1]
        killed = time.monotonic()
        process(victim,"kill")
        result = pending.result(timeout=28)
        after = starts()
        replay = [w for w in WORKERS if (execution_id, job_id) in after[w][len(before[w]):]]
        events = [e["outcome"] for e in sink()["events"] if e["key"] == key]
        return {"worker_killed":victim,"replay_workers":replay,"same_job_on_both":len(replay)==2,
                "time_until_client_finished_s":round(time.monotonic()-killed,2),
                "response":result,"effect_events":events,"committed_effects":events.count("committed")}


def redis_outage(prefix, workflow_id):
    snapshot = counters(workflow_id)
    with ThreadPoolExecutor(max_workers=1) as client:
        docker("stop", "--time", "2", name("redis"))
        began = time.monotonic()
        pending = client.submit(hook, prefix+"-during")
        try:
            time.sleep(4)
        finally:
            docker("start", name("redis"))
        during = pending.result(timeout=27)
        next_request = hook(prefix+"-after")
    return {"elapsed_s":round(time.monotonic()-began,2),
            "before_state":snapshot,"during":during,"after":next_request,
            "after_state":counters(workflow_id)}


def resources():
    values = {}
    command = (
        'for r in main w1 w2; do f=/tmp/c2-$r.pid; if [ -f "$f" ]; then '
        'p=$(cat "$f"); printf "%s " "$r"; awk \'/^VmRSS:/ { print $2 }\' /proc/$p/status; fi; done; '
        'printf "cgroup "; cat /sys/fs/cgroup/memory.max 2>/dev/null || printf "unavailable\\n"'
    )
    for line in docker("exec", name("canvas"), "sh", "-c", command).stdout.splitlines():
        parts = line.split()
        if len(parts) == 2:
            values[parts[0]] = int(parts[1]) if parts[1].isdigit() else parts[1]
    return values


def main():
    os.umask(0o077)
    prefix = "c2-" + secrets.token_hex(4)
    workflow_id = setup()
    wait_for(lambda: all("ready" in process(w,"log").lower() for w in WORKERS),
             "Workers did not announce readiness", seconds=45)
    wait_for(lambda: hook(prefix+"-warm")["http"] == 200, "Published webhook", seconds=30)
    report = {"initial_execution_state": counters(workflow_id)}
    probes = (
        ("serial", lambda: load_sample(prefix+"-serial", 24, 1)),
        ("parallel", lambda: load_sample(prefix+"-parallel", 48, 12)),
        ("limits", resources),
        ("retry", lambda: hook(prefix+"-retry", retry=1)),
        ("duplicate_requests", lambda: [hook(prefix+"-same") for _ in range(2)]),
        ("worker_crash", lambda: worker_crash(prefix)),
        ("redis_outage", lambda: redis_outage(prefix, workflow_id)),
        ("execution_state", lambda: counters(workflow_id)),
    )
    for label, probe in probes:
        try:
            report[label] = probe()
        except Exception as error:
            report[label] = {"error":str(error)[:500]}
        print(json.dumps({label:report[label]}, ensure_ascii=False), flush=True)
        REPORT.write_text(json.dumps(report, indent=2))
        if label == "worker_crash":
            start("queue")
    report["sink_max_open_handlers"] = sink()["peak"]
    REPORT.write_text(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
