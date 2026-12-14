"""Closed-loop substrate benchmark, independent of n8n and the future Rust motor."""
import argparse
import asyncio
import json
import math
import os
from pathlib import Path
import resource
import sqlite3
import tempfile
import time
from uuid import uuid4

import nats
from nats.js.api import ConsumerConfig, StorageType, StreamConfig
import psycopg
import redis

from lab import PORTS, STATE, docker, name

PAYLOAD = "x" * 128
DDL = (
    "CREATE TABLE IF NOT EXISTS c2_bench_job (id TEXT PRIMARY KEY, payload TEXT, state TEXT)",
    "CREATE TABLE IF NOT EXISTS c2_bench_effect (id TEXT PRIMARY KEY)",
)


def process_usage():
    usage = resource.getrusage(resource.RUSAGE_SELF)
    return usage.ru_utime + usage.ru_stime


def service_usage(services):
    result = {}
    command = """for entry in /proc/[0-9]*; do
  label=$(awk '/^Name:/ {print $2; exit}' "$entry/status" 2>/dev/null)
  case "$label" in
    postgres|redis-server|nats-server)
      awk '/^VmRSS:/ {print "rss", $2}' "$entry/status" 2>/dev/null
      if [ -r "$entry/stat" ]; then sed 's/^.*) /stat /' "$entry/stat"; fi
      ;;
  esac
done"""
    for service in services:
        output = docker("exec", name(service), "sh", "-c", command, check=False).stdout
        rows = [line.split() for line in output.splitlines()]
        rss = [int(parts[1]) for parts in rows if parts[0] == "rss"]
        times = [int(parts[12]) + int(parts[13])
                 for parts in rows if parts[0] == "stat" and len(parts) > 13]
        result[service] = {"cpu_ticks":sum(times) if times else None,
                           "summed_rss_kib":sum(rss) if rss else None,
                           "processes_with_rss":len(rss)}
    return result


def make_report(mode, times, elapsed, before, after, cpu, replay):
    sorted_times = sorted(times)
    rss = next(int(line.split()[1]) for line in Path("/proc/self/status").read_text().splitlines()
               if line.startswith("VmRSS:"))

    def percentile(p):
        return round(sorted_times[math.ceil(len(times)*p)-1] * 1000, 3)
    return {
        "mode":mode, "jobs":len(times), "elapsed_s":round(elapsed,4),
        "jobs_per_sec":round(len(times)/elapsed,2), "p50_ms":percentile(.50),
        "p95_ms":percentile(.95), "p99_ms":percentile(.99), "client_cpu_s":round(cpu,5),
        "client_rss_kib_after_recovery":rss,
        "service_snapshots_before":before, "service_snapshots_after":after, "recovery":replay,
    }


def sqlite_run(total, root):
    samples = []
    db_path = root / f"{uuid4().hex}.sqlite"
    conn = sqlite3.connect(db_path, autocommit=True)
    conn.execute("PRAGMA journal_mode=WAL")
    conn.execute("PRAGMA synchronous=FULL")
    for ddl in DDL:
        conn.execute(ddl)

    def job(job_id, reclaim=False, stop_after_commit=False):
        if not reclaim:
            conn.execute("INSERT INTO c2_bench_job VALUES (?,?,'queued')", (job_id, PAYLOAD))
        conn.execute("UPDATE c2_bench_job SET state='leased' WHERE id=?", (job_id,))
        conn.execute("BEGIN IMMEDIATE")
        inserted = conn.execute("INSERT INTO c2_bench_effect VALUES (?) ON CONFLICT DO NOTHING",
                                (job_id,)).rowcount
        if not stop_after_commit:
            conn.execute("UPDATE c2_bench_job SET state='done' WHERE id=?", (job_id,))
        conn.execute("COMMIT")
        return inserted

    start, before_cpu = time.perf_counter(), process_usage()
    for n in range(total):
        tick = time.perf_counter()
        assert job(str(n)) == 1
        samples.append(time.perf_counter() - tick)
    elapsed = time.perf_counter() - start
    cpu = process_usage() - before_cpu
    assert job("failure", stop_after_commit=True) == 1
    conn.close()
    tick = time.perf_counter()
    conn = sqlite3.connect(db_path, autocommit=True)
    conn.execute("PRAGMA synchronous=FULL")
    assert conn.execute("SELECT state FROM c2_bench_job WHERE id='failure'").fetchone()[0] == "leased"
    assert job("failure", reclaim=True) == 0
    recovered = round((time.perf_counter() - tick)*1000, 3)
    conn.close()
    return make_report("A",samples,elapsed,{}, {},cpu,
                       {"reopened_db":True,"conflicting_effects":0,"reclaim_ms":recovered})


class PostgresEffects:
    def __init__(self, password):
        self.connection = psycopg.connect(host="127.0.0.1", port=PORTS["pg"],
                                          dbname="n8n", user="postgres",
                                          password=password, autocommit=True)
        for ddl in DDL:
            self.connection.execute(ddl)

    def enqueue(self, job_id):
        self.connection.execute("INSERT INTO c2_bench_job VALUES (%s,%s,'queued')",
                                (job_id, PAYLOAD))

    def effect(self, job_id, complete=True):
        with self.connection.transaction():
            result = self.connection.execute(
                "INSERT INTO c2_bench_effect VALUES (%s) ON CONFLICT DO NOTHING", (job_id,)
            ).rowcount
            if complete:
                self.connection.execute("UPDATE c2_bench_job SET state='done' WHERE id=%s",
                                        (job_id,))
        return result

    def close(self):
        self.connection.close()


def redis_run(total, config):
    services = ("pg","redis")
    pg = PostgresEffects(config["postgres"])
    broker = redis.Redis(host="127.0.0.1", port=PORTS["redis"],
                         password=config["redis"], socket_timeout=3)
    stream = "c2-bench-" + uuid4().hex
    group = "c2-workers"
    broker.xgroup_create(stream, group, id="0", mkstream=True)
    before = service_usage(services)
    start, before_cpu = time.perf_counter(), process_usage()
    samples = []
    for n in range(total):
        tick = time.perf_counter()
        job_id = f"{stream}-{n}"
        pg.enqueue(job_id)
        published = broker.xadd(stream, {"id": job_id, "payload": PAYLOAD})
        received = broker.xreadgroup(group, "w1", {stream: ">"}, count=1, block=2000)
        assert received[0][1][0][0] == published
        assert pg.effect(job_id) == 1 and broker.xack(stream, group, published) == 1
        samples.append(time.perf_counter() - tick)
    elapsed, cpu = time.perf_counter() - start, process_usage() - before_cpu
    after = service_usage(services)
    job_id = stream+"-replay"
    pg.enqueue(job_id)
    published = broker.xadd(stream, {"id":job_id,"payload":PAYLOAD})
    assert broker.xreadgroup(group,"w1",{stream:">"},count=1,block=2000)[0][1][0][0] == published
    assert pg.effect(job_id, complete=False) == 1
    tick = time.perf_counter()
    time.sleep(.85)
    claimed = broker.xautoclaim(stream, group, "w2", 800)[1]
    assert claimed[0][0] == published and pg.effect(job_id) == 0
    assert broker.xack(stream, group, published) == 1
    recovered = round((time.perf_counter()-tick)*1000,3)
    broker.delete(stream)
    broker.close()
    pg.close()
    return make_report("B",samples,elapsed,before,after,cpu,
                       {"same_message_reclaimed":True,"conflicting_effects":0,"reclaim_ms":recovered})


async def nats_run(total, config):
    services = ("pg","nats")
    pg = PostgresEffects(config["postgres"])
    nc = await nats.connect(f"nats://127.0.0.1:{PORTS['nats']}", token=config["nats"],
                            connect_timeout=3, allow_reconnect=False)
    js = nc.jetstream()
    tag = "c2" + uuid4().hex
    subject = f"bench.{tag}"
    await js.add_stream(StreamConfig(name=tag, subjects=[subject], storage=StorageType.FILE,
                                     num_replicas=1))
    subscription = await js.pull_subscribe(subject, durable="c2-workers",
                                            config=ConsumerConfig(ack_wait=.8, max_deliver=3))
    before = service_usage(services)
    start, before_cpu = time.perf_counter(), process_usage()
    samples = []
    for n in range(total):
        tick = time.perf_counter()
        job_id = f"{tag}-{n}"
        pg.enqueue(job_id)
        await js.publish(subject, json.dumps({"id":job_id,"payload":PAYLOAD}).encode())
        received, = await subscription.fetch(1, timeout=3)
        assert json.loads(received.data)["id"] == job_id and pg.effect(job_id) == 1
        await received.ack_sync(timeout=3)
        samples.append(time.perf_counter()-tick)
    elapsed,cpu = time.perf_counter()-start,process_usage()-before_cpu
    after = service_usage(services)
    job_id = tag+"-replay"
    pg.enqueue(job_id)
    await js.publish(subject,json.dumps({"id":job_id,"payload":PAYLOAD}).encode())
    received, = await subscription.fetch(1,timeout=3)
    assert pg.effect(job_id,complete=False) == 1
    tick = time.perf_counter()
    reclaimed, = await subscription.fetch(1,timeout=4)
    assert reclaimed.metadata.num_delivered == 2 and reclaimed.data == received.data
    assert pg.effect(job_id) == 0
    await reclaimed.ack_sync(timeout=3)
    recovered = round((time.perf_counter()-tick)*1000,3)
    await js.delete_stream(tag)
    await nc.close()
    pg.close()
    return make_report("C",samples,elapsed,before,after,cpu,
                       {"same_message_reclaimed":True,"conflicting_effects":0,"reclaim_ms":recovered})


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--jobs",type=int,default=200)
    parser.add_argument("--rounds",type=int,default=3)
    args = parser.parse_args()
    if args.jobs < 1 or not 1 <= args.rounds <= 3:
        parser.error("Use positive jobs and one to three rounds")
    config = json.loads(STATE.read_text())
    evidence = {"sqlite":sqlite3.sqlite_version, "clock_ticks_per_second":os.sysconf("SC_CLK_TCK"), "results":[]}
    with tempfile.TemporaryDirectory(prefix="reddington-c2-storage-") as directory:
        for round_ in range(args.rounds):
            for mode in ("ABC","BCA","CAB")[round_]:
                if mode=="A":
                    sample = sqlite_run(args.jobs,Path(directory))
                elif mode=="B":
                    sample = redis_run(args.jobs,config)
                else:
                    sample = asyncio.run(nats_run(args.jobs,config))
                evidence["results"].append({"round":round_+1, **sample})
                print(json.dumps(evidence["results"][-1]), flush=True)
    Path("/tmp/reddington-c2-storage-results.json").write_text(json.dumps(evidence,indent=2))


if __name__ == "__main__":
    main()
