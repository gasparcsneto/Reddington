"""Run a disposable PostgreSQL TLS fixture on two dedicated GitHub-hosted jobs."""

import argparse
from contextlib import contextmanager
from hashlib import sha256
from http.client import HTTPConnection
from http.server import BaseHTTPRequestHandler, HTTPServer
from ipaddress import IPv4Address, IPv4Network
import json
from math import ceil
import os
from pathlib import Path
import re
from resource import RUSAGE_CHILDREN, getrusage
from secrets import token_hex
import shutil
import signal
import subprocess
from threading import Thread
from time import monotonic, sleep

from postgres_container_smoke import CONTRACT, FIXTURE_SQL, IMAGE, Lab, archive, docker, executable, exercise_capacity
from postgres_tls_smoke import openssl

CONTROL_PORT = 7443
PG_PORT = 55432
ROUTE_PRIORITY = 5100
ROLE = {"db": ("worker", "rdd_worker"), "worker": ("second", "rdd_worker_second")}
CGNAT = IPv4Network("100.64.0.0/10")
VOLUME_PATH = "/var/lib/postgresql/data"
LIMITS = ("--cpus", "1", "--memory", "256m", "--pids-limit", "80", "--security-opt", "no-new-privileges")
CASES = {"h2": ("commit", "replay"), "h3": ("kill", "stale"), "h4": ("cut", "stale"),
         "h5": ("offline", "restored"), "h6": ("foreign", "revoked", "restored"),
         "h7": ("full", "resumed")}


def command(*args, timeout=15, check=True):
    return subprocess.run(args, capture_output=True, check=check, timeout=timeout)


def verify_workflow():
    if (os.environ.get("GITHUB_ACTIONS"), os.environ.get("GITHUB_EVENT_NAME"),
            os.environ.get("GITHUB_REPOSITORY"), os.environ.get("GITHUB_REF")) != (
            "true", "push", "gasparcsneto/Reddington", "refs/heads/test/rades-postgres-multihost-execution"):
        raise RuntimeError("authorized hosted workflow required")
    if os.environ.get("RUNNER_ENVIRONMENT") != "github-hosted" or os.environ.get("GITHUB_ACTOR") != "gasparcsneto":
        raise RuntimeError("two GitHub-hosted instances required")
    if command("git", "rev-parse", "HEAD").stdout.decode().strip() != os.environ.get("GITHUB_SHA"):
        raise RuntimeError("checkout differs from the candidate SHA")


def run_suffix():
    parts = os.environ["GITHUB_RUN_ID"], os.environ["GITHUB_RUN_ATTEMPT"]
    if not all(re.fullmatch(r"[0-9]{1,20}", part) for part in parts):
        raise RuntimeError("invalid workflow run identity")
    return "-".join(parts)


class TailnetIdentityError(ValueError):
    """An identity failure that can be reported without printing node details."""


def private_address(node, role):
    if role not in ROLE:
        raise TailnetIdentityError("unknown overlay role")
    if (node.get("HostName") != f"rdd-pg-{role}-{run_suffix()}"
            or set(node.get("Tags") or ()) != {f"tag:rades-pg-{role}"}):
        raise TailnetIdentityError(f"{role} overlay identity mismatch")
    try:
        addresses = [IPv4Address(value) for value in (node.get("TailscaleIPs") or ()) if ":" not in value]
    except ValueError:
        raise TailnetIdentityError(f"{role} overlay IPv4 address is malformed") from None
    if len(addresses) != 1 or addresses[0] not in CGNAT:
        raise TailnetIdentityError(f"{role} requires one private overlay IPv4 address")
    return str(addresses[0])


def wait_for(test, seconds, label):
    start = monotonic()
    while monotonic() - start < seconds:
        result = test()
        if result is not None:
            return result
        sleep(.08)
    raise RuntimeError(f"deadline: {label}")


def private_route_pending(own, peer):
    addresses = command("ip", "-j", "-4", "address", "show", "dev", "tailscale0", check=False)
    if addresses.returncode:
        return "overlay interface unavailable"
    interfaces = json.loads(addresses.stdout)
    if len(interfaces) != 1 or not any(address.get("local") == own
                                      for address in interfaces[0]["addr_info"]):
        return "overlay address not installed"
    routes = command("ip", "-j", "-4", "route", "get", peer, check=False)
    if routes.returncode:
        return "overlay route unavailable"
    lookup = json.loads(routes.stdout)
    if len(lookup) != 1 or lookup[0].get("dev") != "tailscale0":
        return "route does not use overlay interface"
    if lookup[0].get("prefsrc", lookup[0].get("src")) != own:
        return "route does not select overlay source"
    return None


def peer_addresses(root, role):
    other_role = "worker" if role == "db" else "db"
    directory = root.parent / "rades-pg-tailnet"
    deadline = monotonic() + 95
    pending = "tailnet backend not running"
    while monotonic() < deadline:
        status = json.loads(command("sudo", str(directory / "tailscale"),
                                    f"--socket={directory / 'tailscale.sock'}", "status", "--json").stdout)
        if status.get("BackendState") == "Running":
            own = private_address(status["Self"], role)
            peers = [node for node in (status.get("Peer") or {}).values()
                     if node.get("HostName") == f"rdd-pg-{other_role}-{run_suffix()}"]
            if len(peers) > 1:
                raise RuntimeError("peer identity is ambiguous")
            if peers:
                peer = private_address(peers[0], other_role)
                if own == peer:
                    raise RuntimeError("tailnet endpoints must have distinct IPv4 addresses")
                # The control plane can advertise a peer before the client installs its kernel route.
                pending = private_route_pending(own, peer)
                if pending is None:
                    return own, peer
            else:
                pending = "private peer not visible"
        else:
            pending = "tailnet backend not running"
        sleep(.25)
    raise RuntimeError(f"deadline: private peer discovery ({pending})")


def boot_fingerprint():
    return sha256(Path("/proc/sys/kernel/random/boot_id").read_bytes()).hexdigest()


def identity_files(root, role):
    # The peer supplies its public CA only. Leaf keys and CA signing keys stay here.
    openssl(root, "req", "-new", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256",
            "-noenc", "-days", "1", "-subj", f"/CN=Reddington {role} lab CA",
            "-addext", "basicConstraints=critical,CA:TRUE", "-addext", "keyUsage=critical,keyCertSign",
            "-keyout", "local-ca.key", "-out", "local-ca.pem")
    worker, _ = ROLE[role]
    leaves = [("coordinator", f"rdd_fixture_coordinator_{role}", "extendedKeyUsage=clientAuth"),
              (worker, f"rdd_fixture_{worker}", "extendedKeyUsage=clientAuth")]
    if role == "db":
        leaves.append(("server", "test-db", "subjectAltName=DNS:db.reddington.test\nextendedKeyUsage=serverAuth"))
    for name, common_name, extension in leaves:
        openssl(root, "req", "-new", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256",
                "-noenc", "-subj", f"/CN={common_name}", "-keyout", f"{name}.key", "-out", "leaf.csr")
        (root / "leaf.ext").write_text(extension + "\n")
        openssl(root, "x509", "-req", "-in", "leaf.csr", "-CA", "local-ca.pem", "-CAkey", "local-ca.key",
                "-CAcreateserial", "-days", "1", "-extfile", "leaf.ext", "-out", f"{name}.pem")
    (root / "local-ca.key").unlink()
    (root / "fixture").touch()


def trust_peer(root, parcel, own_boot):
    if not isinstance(parcel, dict) or set(parcel) != {"boot", "ca"}:
        raise ValueError("invalid pairing parcel")
    boot, ca = parcel["boot"], parcel["ca"]
    if (not isinstance(boot, str) or re.fullmatch(r"[0-9a-f]{64}", boot) is None or boot == own_boot
            or not isinstance(ca, str)
            or re.fullmatch(r"-----BEGIN CERTIFICATE-----\n[A-Za-z0-9+/=\n]{80,3500}-----END CERTIFICATE-----\n", ca) is None):
        raise ValueError("invalid peer CA or shared kernel boot identity")
    path = root / "peer-ca.pem"
    path.write_text(ca)
    openssl(root, "verify", "-no-CApath", "-no-CAstore", "-check_ss_sig", "-CAfile", path.name, path.name)


class Pairing(HTTPServer):
    """Bounded single-peer coordination. It exchanges public CAs and fixture counters only."""

    def __init__(self, local, peer, parcel):
        super().__init__((local, CONTROL_PORT), Control)
        self.peer = peer
        self.parcel = parcel
        self.peer_parcel = None
        self.state = {"phase": "setup", "round": None}
        self.signals = {}

    def verify_request(self, request, address):
        request.settimeout(2)
        return address[0] == self.peer


class Control(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def answer(self, value, code=200):
        body = json.dumps(value).encode()
        self.send_response(code)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        if self.path == "/state" and self.server.peer_parcel is not None:
            self.answer(self.server.state)
        else:
            self.answer({}, 404)

    def do_POST(self):
        try:
            size = int(self.headers.get("Content-Length", ""))
            if not 1 <= size <= 4096:
                raise ValueError
            data = json.loads(self.rfile.read(size))
            if self.path == "/join":
                if self.server.peer_parcel not in (None, data):
                    raise ValueError
                self.server.peer_parcel = data
                self.answer(self.server.parcel)
                return
            key = self.path.removeprefix("/")
            case = re.fullmatch(r"(h[2-7])-([0-2])-([a-z]+)", key)
            ordinary = re.fullmatch(r"preflight|claim-[0-2]|done-[0-2]|finish", key)
            if (self.server.peer_parcel is None or ordinary is None and
                    (case is None or case[3] not in CASES[case[1]])):
                raise ValueError
            if case and signal_key(self.server.state) != key:
                raise ValueError
            if key in self.server.signals and self.server.signals[key] != data:
                raise ValueError
            self.server.signals[key] = data
            self.answer({"ok": True})
        except (ValueError, UnicodeError):
            self.answer({}, 400)


def exchange(address, path, value=None):
    connection = HTTPConnection(address, CONTROL_PORT, timeout=2)
    try:
        connection.request("GET" if value is None else "POST", path,
                           body=None if value is None else json.dumps(value))
        response = connection.getresponse()
        if response.status != 200:
            raise RuntimeError("peer refused fixture coordination")
        payload = response.read(4097)
        if len(payload) > 4096:
            raise RuntimeError("peer response exceeds fixture bound")
        return json.loads(payload)
    finally:
        connection.close()


@contextmanager
def restrict_listeners(own, peer):
    installed = []
    try:
        for port in (CONTROL_PORT, PG_PORT):
            dest = ("-d", own, "-p", "tcp", "--dport", str(port))
            for rule in ((*dest, "-j", "DROP"),
                         ("-i", "lo", "-s", own, *dest, "-j", "ACCEPT"),
                         ("-i", "tailscale0", "-s", peer, *dest, "-j", "ACCEPT")):
                command("sudo", "iptables", "-w", "5", "-I", "INPUT", "1", *rule)
                installed.append(rule)
        yield
    finally:
        failed = False
        for rule in reversed(installed):
            result = command("sudo", "iptables", "-w", "5", "-D", "INPUT", *rule, check=False)
            failed |= result.returncode != 0
        if failed:
            raise RuntimeError("private firewall rule cleanup failed")


@contextmanager
def suspend_private_database_route(address):
    require(IPv4Address(address) in CGNAT, "only the approved peer route can be suspended")
    before = json.loads(command("ip", "-j", "-4", "route", "get", address).stdout)
    require(before[0].get("dev") == "tailscale0", "peer route did not use the expected overlay")
    rules = json.loads(command("ip", "-j", "-4", "rule", "show").stdout)
    require(not any(rule.get("priority") == ROUTE_PRIORITY for rule in rules), "route priority in use")
    rule = ("priority", str(ROUTE_PRIORITY), "to", f"{address}/32", "unreachable")
    command("sudo", "ip", "-4", "rule", "add", *rule)
    try:
        unavailable = command("ip", "-4", "route", "get", address, check=False)
        require(unavailable.returncode != 0, "peer route remained available")
        yield
    finally:
        command("sudo", "ip", "-4", "rule", "del", *rule)
        after = json.loads(command("ip", "-j", "-4", "route", "get", address).stdout)
        require(after == before, "peer route did not restore the original lookup")


class Database:
    def __init__(self, root, own, peer):
        self.root, self.own, self.peer = root, own, peer
        self.name = f"rades-postgres-{run_suffix()}"
        self.bootstrap = f"{self.name}-bootstrap"

    def start(self):
        password = token_hex(32)
        docker("volume", "create", self.name)
        volume = ("-v", f"{self.name}:{VOLUME_PATH}")
        docker("run", "--pull=never", "-d", "--name", self.bootstrap, "--network", "none",
               *LIMITS, *volume, "-e", "POSTGRES_PASSWORD", IMAGE, "postgres", "-c", "listen_addresses=",
               env={**os.environ, "POSTGRES_PASSWORD": password})
        self.when_ready(self.bootstrap)
        docker("exec", "-i", "-u", "postgres", self.bootstrap, "psql", "-XAtq", "-v", "ON_ERROR_STOP=1", "postgres",
               data=FIXTURE_SQL.read_bytes())
        runtime = self.root / "runtime"
        loader = (self.root / "loader").read_text().strip()
        docker("cp", str(runtime), f"{self.bootstrap}:/tmp/rdd-runtime")
        docker("exec", "-u", "postgres", self.bootstrap, "mkdir", "-m", "700", "/tmp/rdd-lab")
        docker("exec", "-u", "postgres", self.bootstrap, "touch", "/tmp/rdd-lab/fixture")
        docker("exec", "-u", "postgres", "-e", "REDDINGTON_LAB_MODE=provision", self.bootstrap,
               f"/tmp/rdd-runtime/{loader}", "--inhibit-cache", "--library-path", "/tmp/rdd-runtime",
               "/tmp/rdd-runtime/test", "--ignored", "--exact", CONTRACT, "--test-threads=1")
        (self.root / "clients.pem").write_bytes((self.root / "local-ca.pem").read_bytes() +
                                                 (self.root / "peer-ca.pem").read_bytes())
        docker("exec", "-i", "-u", "postgres", self.bootstrap, "sh", "-ec",
               'umask 077; mkdir "$PGDATA/rades-tls"; tar -xf - -C "$PGDATA/rades-tls"',
               data=archive(self.root, ["server.pem", "server.key", "clients.pem"]))
        self.write("pg_hba.conf", "local all all trust\n"
                   f"hostssl postgres rdd_coordinator,rdd_worker {self.own}/32 cert map=db\n"
                   f"hostssl postgres rdd_coordinator,rdd_worker_second {self.peer}/32 cert map=worker\n"
                   "host all all all reject\n")
        self.write("pg_ident.conf", "db rdd_fixture_coordinator_db rdd_coordinator\n"
                   "db rdd_fixture_worker rdd_worker\nworker rdd_fixture_coordinator_worker rdd_coordinator\n"
                   "worker rdd_fixture_second rdd_worker_second\n")
        docker("stop", "-t", "4", self.bootstrap)
        docker("rm", self.bootstrap)
        docker("run", "--pull=never", "-d", "--name", self.name, "--network", "host", *LIMITS, *volume,
               IMAGE, "postgres", "-c", f"listen_addresses={self.own}", "-p", str(PG_PORT),
               "-c", "ssl=on", "-c", "ssl_cert_file=rades-tls/server.pem", "-c", "ssl_key_file=rades-tls/server.key",
               "-c", "ssl_ca_file=rades-tls/clients.pem", "-c", "max_connections=20", "-c", "shared_buffers=32MB",
               "-c", "fsync=on", "-c", "synchronous_commit=on", "-c", "full_page_writes=on")
        self.when_ready(self.name)
        listeners = [line.split()[3] for line in command("ss", "-H", "-lnt", "sport", "=", f":{PG_PORT}")
                     .stdout.decode().splitlines()]
        if listeners != [f"{self.own}:{PG_PORT}"]:
            raise RuntimeError("PostgreSQL did not bind exclusively to the private address")

    def when_ready(self, name):
        port = str(PG_PORT if name == self.name else 5432)
        def ready():
            process = docker("exec", name, "cat", "/proc/1/comm", check=False)
            if process.returncode == 0 and process.stdout.strip() == b"postgres":
                result = docker("exec", "-u", "postgres", name, "pg_isready", "-q", "-p", port, check=False)
                if result.returncode == 0:
                    return True
            return None
        wait_for(ready, 25, "PostgreSQL readiness")

    def write(self, name, text):
        docker("exec", "-i", "-u", "postgres", self.bootstrap, "sh", "-ec", 'cat >"$PGDATA/$1"',
               "sh", name, data=text.encode())

    def psql(self, statement):
        return docker("exec", "-u", "postgres", self.name, "psql", "-XAtq", "-p", str(PG_PORT),
                      "-v", "ON_ERROR_STOP=1", "-c", statement, "postgres").stdout

    def ledger(self, run):
        require(type(run) is int and run > 0, "invalid fixture run identity")
        return sha256(self.psql(f"SELECT row_to_json(s) FROM reddington_pure.steps s "
                                f"WHERE run_id={run} ORDER BY node_id")).hexdigest()

    def resource_counters(self):
        def cgroup_value(name):
            return docker("exec", "-u", "postgres", self.name, "cat", f"/sys/fs/cgroup/{name}").stdout

        cpu = dict(row.split() for row in cgroup_value("cpu.stat").splitlines())
        return {"cpu_us": int(cpu[b"usage_usec"]), "memory_peak_bytes": int(cgroup_value("memory.peak"))}

    def client_connections(self):
        return int(self.psql("SELECT count(*) FROM pg_stat_activity WHERE backend_type='client backend'"))

    def close(self):
        for name in (self.name, self.bootstrap):
            docker("rm", "-f", name, check=False)
            if docker("container", "inspect", name, check=False).returncode == 0:
                raise RuntimeError("fixture container still exists")
        docker("volume", "rm", self.name, check=False)
        if docker("volume", "inspect", self.name, check=False).returncode == 0:
            raise RuntimeError("fixture volume still exists")


class Workload:
    def __init__(self, root, role, address):
        self.root = root
        self.role = role
        self.address = address

    def launch(self, mode, **parameters):
        identity, principal = ROLE[self.role]
        values = {"MODE": mode, "ROOT": str(self.root), "ADDRESS": f"{self.address}:{PG_PORT}",
                  "ID": identity, "ROLE": principal, **parameters}
        env = {**os.environ, **{f"REDDINGTON_LAB_{key}": str(value) for key, value in values.items()}}
        cpu = str(min(os.sched_getaffinity(0)))
        return subprocess.Popen(["taskset", "-c", cpu, "prlimit", "--cpu=20:21", "--as=536870912",
                                 str(self.root / "runtime/test"), "--ignored", "--exact", CONTRACT,
                                 "--nocapture", "--test-threads=1"], env=env,
                                stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)

    def run(self, mode, **parameters):
        with self.process(mode, **parameters) as process:
            return self.result(process)

    @staticmethod
    def result(process):
        try:
            return Lab.result(process)
        except (RuntimeError, subprocess.TimeoutExpired):
            raise RuntimeError("Rust fixture assertion or timeout") from None

    @contextmanager
    def process(self, mode, **parameters):
        process = self.launch(mode, **parameters)
        try:
            yield process
        finally:
            if process.poll() is None:
                process.kill()
            process.wait(timeout=5)

    def marker(self, process, name="h1-claimed"):
        def observed():
            if process.poll() is not None:
                raise RuntimeError("worker ended before reporting a claim")
            path = self.root / name
            return json.loads(path.read_text()) if path.is_file() else None
        return wait_for(observed, 7, "worker claim")

    def reset_round(self):
        for name in ("h1-claimed", "h1-go"):
            (self.root / name).unlink(missing_ok=True)

    def held(self, mode, **parameters):
        for name in ("case-ready", "case-go"):
            (self.root / name).unlink(missing_ok=True)
        return self.process(mode, **parameters)


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def signal_key(state):
    return f'{state.get("case")}-{state.get("round")}-{state.get("action")}'


def quantiles(samples):
    ordered = sorted(samples)
    return {f"p{percent}": ordered[ceil(len(ordered) * percent / 100) - 1] for percent in (50, 95)}


def cpu_seconds(stats):
    return stats.ru_utime + stats.ru_stime


def child_resources(before):
    after = getrusage(RUSAGE_CHILDREN)
    return {"cpu_us": round((cpu_seconds(after) - cpu_seconds(before)) * 1_000_000),
            "host_child_peak_rss_kib": after.ru_maxrss}


def h1_db(pair, workload, database):
    workload.run("publish")
    outcomes = []
    for index in range(3):
        workload.reset_round()
        start = monotonic()
        local_before = getrusage(RUSAGE_CHILDREN)
        db_before = database.resource_counters()
        seed = workload.run("h1-seed", ROUND=index)
        runs = [row["run"] for row in seed["admissions"]]
        pair.state = {"phase": "claim", "round": index}
        with workload.process("h1-worker") as local:
            claimed = workload.marker(local)
            peer = wait_for(lambda: pair.signals.get(f"claim-{index}"), 4, "peer worker claim")
            if (not isinstance(peer, dict) or peer.get("worker") != "rdd_worker_second"
                    or peer.get("epoch") != 1 or peer.get("run") not in runs
                    or claimed.get("worker") != "rdd_worker" or claimed.get("run") not in runs
                    or peer["run"] == claimed["run"]):
                raise RuntimeError("worker claims did not prove distinct hosts and runs")
            simultaneous = database.client_connections()
            require(simultaneous >= 5, "worker sessions were not concurrently present")
            pair.state = {"phase": "execute", "round": index}
            (workload.root / "h1-go").touch()
            local_result = workload.result(local)
        remote_result = wait_for(lambda: pair.signals.get(f"done-{index}"), 20, "peer worker completion")
        checked = workload.run("h1-audit", RUNS=json.dumps(runs))
        db_after = database.resource_counters()
        elapsed = monotonic() - start
        local_steps, peer_steps = local_result["completed_steps"], remote_result.get("completed_steps")
        if (type(peer_steps) is not int or peer_steps < 1 or local_steps < 1
                or peer_steps + local_steps != checked["completed_steps"]):
            raise RuntimeError("worker totals did not match persisted completions")
        outcomes.append({"repetition": index + 1, "runs": checked["completed_runs"],
                         "db_worker_steps": local_steps, "peer_worker_steps": peer_steps,
                         "admission_us": quantiles([row["elapsed_us"] for row in seed["admissions"]]),
                         "submit_to_completion_ms": quantiles(checked["completion_ms"]),
                         "runs_per_second_with_check": round(len(runs) / elapsed, 3),
                         "server_peak_observed_connections": simultaneous,
                         "server_cpu_us": db_after["cpu_us"] - db_before["cpu_us"],
                         "server_memory_peak_bytes": db_after["memory_peak_bytes"],
                         "worker_host": remote_result["resources"],
                         "db_host_fixture": child_resources(local_before),
                         "elapsed_ms": round(elapsed * 1000)})
    print(json.dumps({"scope": "independent hosted Linux runners", "case": "H1",
                      "distinct_kernel_boots": True, "mtls_and_privileges": "verified",
                      "observations": outcomes}), flush=True)


def h1_worker(address, workload):
    overlay_samples = []
    for _ in range(5):
        t0 = monotonic()
        exchange(address, "/state")
        overlay_samples.append(round((monotonic() - t0) * 1_000_000))
    print(json.dumps({"private_overlay_application_rtt_us": quantiles(overlay_samples),
                      "samples": len(overlay_samples), "build": "debug"}), flush=True)
    for index in range(3):
        def phase(expected):
            state = exchange(address, "/state")
            return True if state == {"phase": expected, "round": index} else None
        wait_for(lambda: phase("claim"), 30, "peer admission round")
        workload.reset_round()
        before = getrusage(RUSAGE_CHILDREN)
        with workload.process("h1-worker") as worker:
            exchange(address, f"/claim-{index}", workload.marker(worker))
            wait_for(lambda: phase("execute"), 4, "simultaneous worker release")
            (workload.root / "h1-go").touch()
            completed = workload.result(worker)
            exchange(address, f"/done-{index}", completed | {"resources": child_resources(before)})


def remote_case(workload, case, action, parameters):
    match case, action:
        case ("h2", "commit") | ("h3", "kill"):
            mode = "case-hold" if case == "h2" else "case-claim"
            with workload.held(mode, **parameters) as process:
                observed = workload.marker(process, "case-ready")
                process.kill()
                require(process.wait(timeout=3) == -signal.SIGKILL, "fixture process survived interruption")
                return observed
        case ("h4", "cut"):
            with workload.held("case-route", **parameters) as process:
                workload.marker(process, "case-ready")
                with suspend_private_database_route(workload.address):
                    (workload.root / "case-go").touch()
                    result = workload.result(process)
                    sleep(.75)  # Leave time for independent probes of the still-running database.
                    return result
        case _:
            modes = {("h2", "replay"): "case-replay", ("h3", "stale"): "stale",
                     ("h4", "stale"): "stale", ("h5", "offline"): "case-unavailable",
                     ("h5", "restored"): "case-replay", ("h6", "foreign"): "foreign",
                     ("h6", "revoked"): "case-revoked", ("h6", "restored"): "privileges",
                     ("h7", "full"): "case-capacity", ("h7", "resumed"): "case-submit"}
            return workload.run(modes[case, action], **parameters)


def cases_worker(address, workload):
    for case, actions in CASES.items():
        for index in range(3):
            for action in actions:
                expected = f"{case}-{index}-{action}"

                def current():
                    state = exchange(address, "/state")
                    return state if signal_key(state) == expected else None

                state = wait_for(current, 55, "next private fixture action")
                try:
                    result = remote_case(workload, case, action, state["parameters"])
                except RuntimeError:
                    raise RuntimeError(f"worker fixture failed during {case.upper()} repetition {index + 1} "
                                       f"action {action}") from None
                exchange(address, f"/{expected}", result)
    wait_for(lambda: True if exchange(address, "/state")["phase"] == "finish" else None,
             35, "server completion")
    exchange(address, "/finish", {"ok": True})


def cases_db(pair, workload, database):
    for case in CASES:
        for index in range(3):
            key = f"{case}-{index}"
            started = monotonic()

            def remote(action, require_local_connection=False, **parameters):
                state = {"phase": "case", "case": case, "round": index,
                         "action": action, "parameters": parameters}
                pair.state = state
                last_probe = monotonic()
                local_checks = 0

                def reply():
                    nonlocal last_probe, local_checks
                    received = pair.signals.get(signal_key(state))
                    if received is None and require_local_connection and monotonic() - last_probe >= .25:
                        workload.run("case-stats")
                        local_checks += 1
                        last_probe = monotonic()
                    return received

                result = wait_for(reply, 22, f"peer {case.upper()} repetition {index + 1} action {action}")
                if require_local_connection:
                    require(local_checks > 0, "no concurrent local PostgreSQL probe")
                    result["db_available_checks"] = local_checks
                return result

            def audit(run, expired=0):
                return workload.run("case-audit", RUN=run, EXPIRED=expired)

            match case:
                case "h2":
                    committed = remote("commit", KEY=key)
                    replay = remote("replay", KEY=key)
                    require(replay == {**committed, "reused": True}, "retry changed admission receipt")
                    workload.run("case-drain", LIMIT=2)
                    report = audit(replay["run"]) | {"receipt_reused": True}
                case "h3" | "h4":
                    run = workload.run("case-submit", KEY=key)["run"]
                    failure = remote("kill" if case == "h3" else "cut", require_local_connection=case == "h4", RUN=run)
                    observed = monotonic()
                    claim = failure if case == "h3" else failure["claim"]
                    require(claim["run"] == run and claim["worker"] == "rdd_worker_second",
                            "peer did not hold the expected lease")
                    replacement = workload.run("takeover", CLAIM=json.dumps(claim))
                    require(replacement["epoch"] == claim["epoch"] + 1, "recovery did not advance fencing epoch")
                    require(remote("stale", CLAIM=json.dumps(claim)) == {"stale_lease_refused": True},
                            "old worker lease was not refused")
                    report = audit(run, expired=1) | {"fencing_advanced": True}
                    report["observed_recovery_ms"] = round((monotonic() - observed) * 1000)
                    if case == "h4":
                        report["route_error_ms"] = failure["route_error_ms"]
                        report["db_available_checks"] = failure["db_available_checks"]
                case "h5":
                    paused = workload.run("case-submit", KEY=key)["run"]
                    workload.run("case-drain", LIMIT=2)
                    audit(paused)
                    durable = workload.run("case-snapshot", RUN=paused), database.ledger(paused)
                    started_outage = monotonic()
                    docker("kill", database.name)
                    unavailable = remote("offline")
                    docker("start", database.name)
                    database.when_ready(database.name)
                    available = monotonic()
                    replay = remote("restored", KEY=key)
                    recovered = workload.run("case-snapshot", RUN=paused), database.ledger(paused)
                    require(replay == {"run": paused, "reused": True} and recovered == durable,
                            "database restart changed committed receipt or events")
                    workload.run("case-submit", KEY=f"{key}-resumed")
                    workload.run("case-drain", LIMIT=2)
                    report = {"same_volume": True, "receipt_reused": True, **unavailable,
                              "availability_ms": round((available - started_outage) * 1000),
                              "resume_ms": round((monotonic() - available) * 1000)}
                case "h6":
                    admitted = workload.run("case-submit", KEY=key)["run"]
                    with workload.held("case-claim", RUN=admitted) as local:
                        claim = workload.marker(local, "case-ready")
                        baseline = workload.run("case-snapshot", RUN=admitted), database.ledger(admitted)
                        require(remote("foreign", CLAIM=json.dumps(claim)) == {"stale_lease_refused": True},
                                "a distinct client retained foreign lease authority")
                        database.psql("ALTER ROLE rdd_worker_second NOLOGIN; SELECT pg_terminate_backend(pid) "
                                      "FROM pg_stat_activity WHERE usename='rdd_worker_second'")
                        try:
                            report = remote("revoked")
                            require(report == {"revoked_identity_refused": True}, "revoked role could authenticate")
                            current = workload.run("case-snapshot", RUN=admitted), database.ledger(admitted)
                            require(current == baseline, "refused requests altered queue state")
                        finally:
                            database.psql("ALTER ROLE rdd_worker_second LOGIN")
                        require(remote("restored")["direct_worker_write"] == "42501", "worker SQL grant widened")
                        (workload.root / "case-go").touch()
                        workload.result(local)
                    workload.run("case-drain", LIMIT=1)
                    report |= audit(admitted)
                case "h7":
                    db_before = database.resource_counters()
                    report = exercise_capacity(key, workload.run, workload.run, remote)
                    db_after = database.resource_counters()
                    report["server_cpu_us"] = db_after["cpu_us"] - db_before["cpu_us"]
                    report["server_memory_peak_bytes"] = db_after["memory_peak_bytes"]
            print(json.dumps({"case": case.upper(), "repetition": index + 1,
                              "elapsed_ms": round((monotonic() - started) * 1000), **report}), flush=True)
    pair.state = {"phase": "finish", "round": None}
    wait_for(lambda: pair.signals.get("finish"), 15, "peer teardown acknowledgement")


def run(root, role):
    own, peer = peer_addresses(root, role)
    boot = boot_fingerprint()
    parcel = {"boot": boot, "ca": (root / "local-ca.pem").read_text()}
    address = own if role == "db" else peer
    workload = Workload(root, role, address)
    if role == "worker":
        def join():
            try:
                return exchange(peer, "/join", parcel)
            except OSError:
                return None
        trust_peer(root, wait_for(join, 95, "trust exchange"), boot)
        shutil.copyfile(root / "peer-ca.pem", root / "ca.pem")
        wait_for(lambda: True if exchange(peer, "/state")["phase"] == "preflight" else None,
                 90, "private PostgreSQL startup")
        workload.run("privileges")
        exchange(peer, "/preflight", {"ok": True})
        h1_worker(peer, workload)
        cases_worker(peer, workload)
        return

    database = Database(root, own, peer)
    with restrict_listeners(own, peer), Pairing(own, peer, parcel) as pair:
        thread = Thread(target=pair.serve_forever, daemon=True)
        thread.start()
        try:
            trust_peer(root, wait_for(lambda: pair.peer_parcel, 95, "peer trust offer"), boot)
            shutil.copyfile(root / "local-ca.pem", root / "ca.pem")
            database.start()
            workload.run("privileges")
            pair.state = {"phase": "preflight", "round": None}
            if wait_for(lambda: pair.signals.get("preflight"), 25, "peer mTLS check") != {"ok": True}:
                raise RuntimeError("peer did not prove identity isolation")
            h1_db(pair, workload, database)
            cases_db(pair, workload, database)
        finally:
            pair.shutdown()
            thread.join(timeout=4)
            database.close()


def finish_signal(_signum, _frame):
    raise SystemExit("fixture interrupted")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("stage", choices=("prepare", "run", "cleanup"))
    parser.add_argument("role", choices=ROLE)
    parser.add_argument("root", type=Path)
    args = parser.parse_args()
    verify_workflow()
    root = Path(os.environ["RUNNER_TEMP"]) / "rades-postgres"
    if args.root != root or root.is_symlink():
        parser.error("fixture must use the private runner directory")
    signal.signal(signal.SIGTERM, finish_signal)
    os.umask(0o077)
    try:
        if args.stage == "prepare":
            root.mkdir(mode=0o700)
            if args.role == "db":
                command("docker", "pull", IMAGE, timeout=100)
            _, loader = executable(root, offline=False)
            (root / "loader").write_text(loader)
            identity_files(root, args.role)
        elif args.stage == "run":
            run(root, args.role)
        else:
            if args.role == "db":
                Database(root, "", "").close()
            if root.exists():
                shutil.rmtree(root)
    except (subprocess.SubprocessError, OSError, ValueError, RuntimeError) as error:
        # Low-level diagnostics can contain private addresses. Only our bounded labels are emitted.
        label = str(error) if type(error) in (RuntimeError, TailnetIdentityError) else type(error).__name__
        parser.exit(1, f"multi-host fixture: {label}\n")


if __name__ == "__main__":
    main()
