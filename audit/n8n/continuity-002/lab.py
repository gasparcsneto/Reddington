"""Disposable Continuity 002 laboratory. All published sockets bind to loopback."""

import argparse
import concurrent.futures
import json
import os
from pathlib import Path
import secrets
import subprocess
import time
import urllib.error
import urllib.request

PREFIX = "reddington-c2"
DOCKER = ("docker", "--host=unix:///run/codex-docker/docker.sock")
IMAGES = {
    "n8n": "docker.n8n.io/n8nio/n8n@sha256:e0ecd0ca1c41f61a26187391d562ca73b9e6e92dc3a383b546457c6ba5f7972b",
    "pg": "postgres@sha256:bb377b7239d2774ac8cc76f481596ce96c5a6b5e9d141f6d0a0ee371a6e7c0f2",
    "redis": "redis@sha256:02f2cc4882f8bf87c79a220ac958f58c700bdec0dfb9b9ea61b62fb0e8f1bfcf",
    "node": "node@sha256:116b800c3754b440ee0aa3ed2f20f5bf3d99a554bfd9adeea09ea8017f6e85f5",
    "nats": "nats@sha256:88fe8e0e09d6084a06b3d4dbbffbca70fa632b1ad981af8473da23c446630957",
}
PORTS = {"canvas": 15678, "main": 15679, "pg": 15432, "redis": 16379, "nats": 14222}
CONTAINERS = ("relay", "canvas", "sink", "pg", "redis", "nats")
STATE = Path(os.environ.get("REDDINGTON_C2_STATE", "/tmp/reddington-c2-state.json"))
HTTP = urllib.request.build_opener(urllib.request.ProxyHandler({}))


def name(service):
    return f"{PREFIX}-{service}"


def docker(*args, input=None, check=True):
    result = subprocess.run([*DOCKER, *args], input=input, text=True, capture_output=True, timeout=160)
    if check and result.returncode:
        raise RuntimeError(f"Docker {args[0]} failed (exit {result.returncode}): {result.stderr.strip()}")
    return result


def owned(service):
    label = docker("inspect", "-f", '{{index .Config.Labels "reddington.audit"}}',
                   name(service), check=False)
    return label.returncode == 0 and label.stdout.strip() == "continuity-002"


def run(service, image, *, env=None, args=(), memory="1024m", cpu="1", extra=()):
    if owned(service):
        running = docker("inspect", "-f", "{{.State.Running}}", name(service)).stdout.strip()
        if running == "false":
            docker("start", name(service))
        return
    variables = [arg for key, value in (env or {}).items() for arg in ("--env", f"{key}={value}")]
    docker("run", "-d", "--pull", "never", "--name", name(service), "--network", PREFIX,
           "--label", "reddington.audit=continuity-002", "--security-opt", "no-new-privileges",
           "--memory", memory, "--cpus", cpu, *extra, *variables, IMAGES[image], *args)


def relay():
    if not owned("relay"):
        listeners = [arg for port in PORTS.values()
                     for arg in ("-p", f"127.0.0.1:{port}:{port}")]
        program = """
const net = require('node:net');
const targets = JSON.parse(process.argv[1]);
for (const [local, [host, port]] of Object.entries(targets)) {
    net.createServer(incoming => {
        const outgoing = net.connect({host, port});
        incoming.on('error', () => outgoing.destroy());
        outgoing.on('error', () => incoming.destroy());
        incoming.pipe(outgoing).pipe(incoming);
    }).listen(Number(local), '0.0.0.0');
}
"""
        internal = {"canvas": 5678, "main": 5680, "pg": 5432, "redis": 6379, "nats": 4222}
        targets = {port: [name("canvas" if service == "main" else service), internal[service]] for service, port in PORTS.items()}
        docker("run", "-d", "--pull", "never", "--name", name("relay"),
               "--label", "reddington.audit=continuity-002", "--network", "bridge",
               "--cap-drop", "ALL", "--security-opt", "no-new-privileges",
               "--memory", "128m", "--cpus", "0.25", *listeners,
               "--entrypoint", "node", IMAGES["node"], "-e", program, json.dumps(targets))
        docker("network", "connect", PREFIX, name("relay"))


def n8n_environment():
    return {
        "N8N_PROTOCOL": "http", "N8N_SECURE_COOKIE": "false",
        "N8N_DIAGNOSTICS_ENABLED": "false", "N8N_VERSION_NOTIFICATIONS_ENABLED": "false",
        "N8N_TEMPLATES_ENABLED": "false", "N8N_PERSONALIZATION_ENABLED": "false",
        "EXECUTIONS_DATA_SAVE_ON_SUCCESS": "all", "EXECUTIONS_DATA_SAVE_ON_ERROR": "all",
    }


def wait_for(predicate, label, seconds=100):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if predicate():
            return
        time.sleep(1)
    raise TimeoutError(label)


def http_ready(service):
    try:
        with HTTP.open(f"http://127.0.0.1:{PORTS[service]}/healthz/readiness", timeout=2) as r:
            return r.status == 200
    except (OSError, urllib.error.URLError):
        return False


def process(role, action, env=None):
    pid_path = f"/tmp/c2-{role}.pid"
    log_path = f"/tmp/c2-{role}.log"
    if action == "kill":
        docker("exec", name("canvas"), "sh", "-c",
               f'kill -KILL "$(cat {pid_path})" && rm -f {pid_path}')
        return
    if action == "log":
        return docker("exec", name("canvas"), "cat", log_path).stdout

    port, broker = {"main": (5680, 5690), "w1": (5681, 5691), "w2": (5682, 5692)}[role]
    no_proxy = "localhost,127.0.0.1,reddington-c2-sink,reddington-c2-pg,reddington-c2-redis"
    variables = {**env, "NO_PROXY": no_proxy, "no_proxy": no_proxy, "N8N_PORT": str(port), "QUEUE_HEALTH_CHECK_PORT": str(port),
                 "N8N_RUNNERS_BROKER_PORT": str(broker),
                 "N8N_USER_FOLDER": f"/tmp/c2-n8n-{role}",
                 "NODE_OPTIONS": "--max-old-space-size=640"}
    args = [arg for key, value in variables.items() for arg in ("--env", f"{key}={value}")]
    subcommand = "start" if role == "main" else "worker --concurrency=2"
    docker("exec", "-d", *args, name("canvas"), "sh", "-c",
           f'if [ -f {pid_path} ] && kill -0 "$(cat {pid_path})" 2>/dev/null; then exit; fi; '
           f'echo $$ > {pid_path}; exec n8n {subcommand} >> {log_path} 2>&1')


def start_sink():
    program = Path(__file__).with_name("sink.js").read_text()
    run("sink", "node", extra=("--entrypoint", "node"), args=("-e", program),
        memory="128m", cpu="0.25")


def start(mode):
    os.umask(0o077)
    config = json.loads(STATE.read_text()) if STATE.exists() else {
        "postgres": secrets.token_hex(20), "redis": secrets.token_hex(20),
        "encryption": secrets.token_hex(32), "nats": secrets.token_hex(20),
    }
    if not STATE.exists():
        STATE.write_text(json.dumps(config))
    found = docker("network", "inspect", PREFIX, "--format", "{{.Internal}}", check=False)
    if found.returncode:
        docker("network", "create", "--internal", "--label",
               "reddington.audit=continuity-002", PREFIX)
    elif found.stdout.strip() != "true":
        raise RuntimeError("Expected an internal network")

    relay()
    if mode == "canvas":
        run("canvas", "n8n", env=n8n_environment())
        wait_for(lambda: http_ready("canvas"), "Canvas HTTP readiness")
        return
    with concurrent.futures.ThreadPoolExecutor(max_workers=3) as pool:
        pg = pool.submit(run, "pg", "pg", env={"POSTGRES_PASSWORD": config["postgres"],
                                              "POSTGRES_DB": "n8n"},
                         memory="512m", cpu="0.75", args=("-c", "shared_buffers=64MB"))
        redis = pool.submit(run, "redis", "redis", memory="256m", cpu="0.5",
                            args=("redis-server", "--appendonly", "yes", "--appendfsync", "everysec",
                                  "--requirepass", config["redis"], "--maxmemory", "128mb",
                                  "--maxmemory-policy", "noeviction"))
        nats = pool.submit(run, "nats", "nats", memory="256m", cpu="0.5",
                           args=("-js", "-sd", "/data", "--auth", config["nats"]))
        for service in (pg, redis, nats):
            service.result()
    wait_for(lambda: docker("exec", name("pg"), "pg_isready",
                            "-U", "postgres", "-d", "n8n", check=False).returncode == 0, "PostgreSQL readiness")

    if mode == "stores":
        return
    start_sink()
    queue = {**n8n_environment(), "EXECUTIONS_MODE": "queue", "DB_TYPE": "postgresdb",
             "DB_POSTGRESDB_HOST": name("pg"), "DB_POSTGRESDB_DATABASE": "n8n",
             "DB_POSTGRESDB_USER": "postgres", "DB_POSTGRESDB_PASSWORD": config["postgres"],
             "QUEUE_BULL_REDIS_HOST": name("redis"), "QUEUE_BULL_REDIS_PASSWORD": config["redis"],
             "N8N_ENCRYPTION_KEY": config["encryption"], "QUEUE_HEALTH_CHECK_ACTIVE": "true",
             "QUEUE_WORKER_LOCK_DURATION": "6000", "QUEUE_WORKER_LOCK_RENEW_TIME": "1500",
             "QUEUE_WORKER_STALLED_INTERVAL": "3500", "QUEUE_BULL_REDIS_TIMEOUT_THRESHOLD": "10000"}
    run("canvas", "n8n", env=n8n_environment(), memory="2304m", cpu="2")
    process("main", "start", queue)
    wait_for(lambda: http_ready("main"), "Queue main HTTP readiness")
    with concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
        workers = [pool.submit(process, w, "start", queue)
                   for w in ("w1", "w2")]
        for worker in workers:
            worker.result()


def stop():
    for service in CONTAINERS:
        if owned(service):
            docker("rm", "-f", "-v", name(service))
    label = docker("network", "inspect", PREFIX, "--format",
                   '{{index .Labels "reddington.audit"}}', check=False)
    if label.returncode == 0 and label.stdout.strip() == "continuity-002":
        docker("network", "rm", PREFIX)
    STATE.unlink(missing_ok=True)
    for service in ("canvas","ui","main"):
        Path(f"/tmp/reddington-c2-{service}-password").unlink(missing_ok=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("canvas", "stores", "queue", "stop"))
    mode = parser.parse_args().mode
    if mode == "stop":
        stop()
    else:
        start(mode)
