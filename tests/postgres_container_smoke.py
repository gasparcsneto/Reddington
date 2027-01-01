"""Qualify the Rust TLS port on one host with disposable Docker namespaces."""

import argparse
import io
import json
import os
from pathlib import Path
import re
from secrets import token_hex
import shutil
import subprocess
import tarfile
from tempfile import TemporaryDirectory
from time import monotonic, sleep
from uuid import uuid4

from postgres_tls_smoke import certificates

IMAGE = "postgres@sha256:bb377b7239d2774ac8cc76f481596ce96c5a6b5e9d141f6d0a0ee371a6e7c0f2"
ROOT = "/tmp/rdd-lab"
CONTRACT = "postgres_container::postgres_multi_container_contract"
FIXTURE_SQL = Path(__file__).with_name("fixtures") / "postgres_authority.sql"
WORKERS = {"broker-a": ("worker", "rdd_worker"), "broker-b": ("second", "rdd_worker_second")}


def docker(*args, data=None, check=True, env=None):
    return subprocess.run(["docker", *args], input=data, check=check, timeout=35, env=env,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE)


def output(*args):
    return docker(*args).stdout.decode().strip()


def executable(root, offline):
    command = ["cargo", "test", "--locked", "--features", "postgres-tls",
               "--test", "postgres_pure_admission", "--no-run", "--message-format=json"]
    if offline:
        command.append("--offline")
    lines = subprocess.check_output(command, timeout=300).splitlines()
    targets = [entry["executable"] for entry in map(json.loads, lines)
               if entry.get("target", {}).get("name") == "postgres_pure_admission"
               and entry.get("executable")]
    if len(targets) != 1:
        raise RuntimeError("fixture build did not identify the Rust test executable")
    binary = Path(targets[0])
    runtime = root / "runtime"
    runtime.mkdir()
    runtime.chmod(0o755)
    shutil.copy2(binary, runtime / "test")
    (runtime / "test").chmod(0o755)
    loader = None
    # Copy this build's ELF loader and non-system fixture dependencies for the Alpine container.
    for row in subprocess.check_output(["ldd", str(binary)], text=True, timeout=10).splitlines():
        path = next((field for field in row.split() if field.startswith("/")), None)
        if path is not None:
            path = Path(path)
            shutil.copy2(path, runtime / path.name)
            if path.name.startswith("ld-linux"):
                loader = path.name
    if loader is None:
        raise RuntimeError("fixture requires a dynamically linked glibc Rust build")
    return runtime, loader


def archive(root, names):
    stream = io.BytesIO()
    with tarfile.open(fileobj=stream, mode="w") as entries:
        for name in names:
            entries.add(root / name, arcname=name, recursive=False)
    return stream.getvalue()


def exercise_capacity(key, db, worker, peer):
    initial = db("case-stats")
    capacity = db("case-fill", KEY=key)["capacity"]
    report = peer("full", KEY=key)
    if report != {"capacity_rejected": True, "replay_reused": True}:
        raise RuntimeError("backpressure mismatch")
    freed = worker("case-free-slot")["completed_steps"]
    receipt = peer("resumed", KEY=f"{key}-overflow")
    if receipt["reused"] is not False:
        raise RuntimeError("queue did not resume")
    # The fixture workflows each have two nodes. Exactly one run was added after backpressure.
    worker("case-drain", LIMIT=(capacity + 1) * 2 - freed)
    db("case-audit", RUN=receipt["run"], EXPIRED=0)
    final = db("case-stats")
    if (final["queued"] or final["running"]
            or final["succeeded"] - initial["succeeded"] != capacity + 1):
        raise RuntimeError("capacity fixture did not reach the expected terminal state")
    return report | {"capacity": capacity, "steps_until_slot_freed": freed,
                     "completed_runs": capacity + 1}


class Lab:
    def __init__(self, root, runtime, loader):
        self.root = root
        self.runtime = runtime
        self.loader = loader
        self.prefix = "rdd-pg-" + uuid4().hex[:12]
        self.network = self.prefix
        self.containers = []
        self.address = ""

    def name(self, label):
        return f"{self.prefix}-{label}"

    def start(self, label, *args, database=False):
        name = self.name(label)
        self.containers.append(name)
        run = ["run", "--pull=never", "--detach", "--name", name, "--network", self.network,
               "--memory", "256m", "--cpus", "1", "--pids-limit", "80",
               "--security-opt", "no-new-privileges"]
        env = None
        if database:
            run.extend(["--network-alias", "db.reddington.test", "-e", "POSTGRES_PASSWORD",
                        "-e", "POSTGRES_HOST_AUTH_METHOD=scram-sha-256"])
            env = {**os.environ, "POSTGRES_PASSWORD": token_hex(32)}
        else:
            run.extend(["--cap-drop", "ALL", "--user", "postgres", "--entrypoint", "sleep"])
        docker(*run, IMAGE, *args, env=env)
        docker("cp", str(self.runtime), f"{name}:/tmp/rdd-runtime")
        docker("exec", "-u", "postgres", name, "mkdir", "-m", "700", ROOT)
        docker("exec", "-u", "postgres", name, "touch", ROOT + "/fixture")

    def certs(self, label, peers):
        names = ["ca.pem", *(f"{peer}.{kind}" for peer in peers for kind in ("pem", "key"))]
        docker("exec", "-i", "-u", "postgres", self.name(label), "sh", "-ec",
               'umask 077; tar -xf - -C "$1"', "sh", ROOT, data=archive(self.root, names))

    def setup(self):
        docker("network", "create", "--internal", self.network)
        assert output("network", "inspect", "--format", "{{.Internal}}", self.network) == "true"
        self.start("db", "postgres", "-c", "listen_addresses=*", database=True)
        database = self.name("db")
        self.wait_database()
        self.certs("db", ("server",))
        self.psql(FIXTURE_SQL.read_text())
        self.psql(
            "ALTER SYSTEM SET ssl = on;"
            f"ALTER SYSTEM SET ssl_cert_file = '{ROOT}/server.pem';"
            f"ALTER SYSTEM SET ssl_key_file = '{ROOT}/server.key';"
            f"ALTER SYSTEM SET ssl_ca_file = '{ROOT}/ca.pem';"
        )
        self.file("pg_hba.conf", "local all all trust\n"
                  "hostssl postgres rdd_coordinator,rdd_worker,rdd_worker_second all cert map=lab\n"
                  "host all all all reject\n")
        self.file("pg_ident.conf", "lab rdd_fixture_coordinator rdd_coordinator\n"
                  "lab rdd_fixture_worker rdd_worker\nlab rdd_fixture_second rdd_worker_second\n")
        self.psql("SELECT pg_reload_conf();")
        deadline = monotonic() + 8
        while self.psql("SHOW ssl;") != "on":
            if monotonic() >= deadline:
                raise RuntimeError("TLS reload failed")
            sleep(.1)
        self.rust("db", "provision")
        inspect = json.loads(output("inspect", database))[0]
        assert not inspect["HostConfig"]["PortBindings"]
        ip = inspect["NetworkSettings"]["Networks"][self.network]["IPAddress"]
        self.address = f"{ip}:5432"
        for label in ("coord-a", "coord-b", *WORKERS):
            self.start(label, "240")
            peers = ("coordinator", WORKERS[label][0]) if label in WORKERS else ("coordinator",)
            self.certs(label, peers)
        namespaces = {output("exec", name, "readlink", "/proc/self/ns/net") for name in self.containers}
        assert len(namespaces) == 5

    def wait_database(self):
        deadline = monotonic() + 20
        while docker("exec", self.name("db"), "pg_isready", "-q", "-h", "localhost", check=False).returncode:
            if monotonic() >= deadline:
                raise RuntimeError("PostgreSQL did not become ready")
            sleep(.2)

    def file(self, name, content):
        docker("exec", "-i", "-u", "postgres", self.name("db"), "sh", "-ec",
               'cat >"$PGDATA/$1"', "sh", name, data=content.encode())

    def psql(self, sql):
        return docker("exec", "-i", "-u", "postgres", self.name("db"), "psql", "-XAtq",
                      "-v", "ON_ERROR_STOP=1", "postgres", data=sql.encode()).stdout.decode().strip()

    def rust_command(self, label, mode, **values):
        env = {"MODE": mode, "ADDRESS": self.address, **values}
        if label in WORKERS:
            env["ID"], env["ROLE"] = WORKERS[label]
        args = [arg for key, value in env.items() for arg in ("-e", f"REDDINGTON_LAB_{key}={value}")]
        return ["docker", "exec", "-u", "postgres", *args, self.name(label),
                f"/tmp/rdd-runtime/{self.loader}", "--inhibit-cache", "--library-path",
                "/tmp/rdd-runtime", "/tmp/rdd-runtime/test", "--ignored", "--exact", CONTRACT,
                "--nocapture", "--test-threads=1"]

    def launch(self, label, mode):
        return subprocess.Popen(self.rust_command(label, mode), stdout=subprocess.PIPE,
                                stderr=subprocess.STDOUT, text=True)

    @staticmethod
    def result(process):
        stdout, _ = process.communicate(timeout=35)
        if process.returncode != 0:
            raise RuntimeError(stdout)
        lines = [json.loads(match[1]) for match in re.finditer(r"LAB (\{[^\n]*\})", stdout)]
        if len(lines) > 1:
            raise RuntimeError("ambiguous fixture observation")
        return next(iter(lines), None)

    def rust(self, label, mode, **values):
        process = subprocess.Popen(self.rust_command(label, mode, **values), stdout=subprocess.PIPE,
                                   stderr=subprocess.STDOUT, text=True)
        return self.result(process)

    def signal(self, label, marker):
        docker("exec", "-u", "postgres", self.name(label), "touch", f"{ROOT}/{marker}")

    def observe(self, label, marker, process):
        deadline = monotonic() + 15
        while monotonic() < deadline:
            record = docker("exec", "-u", "postgres", self.name(label), "cat", f"{ROOT}/{marker}",
                            check=False)
            if record.returncode == 0:
                try:
                    return json.loads(record.stdout)
                except json.JSONDecodeError:
                    pass  # The fixture may have just opened the file for writing.
            if process.poll() is not None:
                self.result(process)
                raise RuntimeError(f"fixture exited before {marker}")
            sleep(.05)
        raise RuntimeError(f"fixture did not reach {marker}")

    def concurrent(self, labels, mode):
        processes = [self.launch(label, mode) for label in labels]
        for label, process in zip(labels, processes):
            self.observe(label, mode + "-ready", process)
        for label in labels:
            self.signal(label, mode + "-go")
        return processes

    def exercise(self):
        self.rust("coord-a", "publish")
        privilege = self.rust("broker-a", "privileges")
        labels = ("coord-a", "coord-b")
        receipts = [self.result(p) for p in self.concurrent(labels, "submit")]
        assert receipts[0]["run"] == receipts[1]["run"]
        assert {receipt["reused"] for receipt in receipts} == {True, False}

        labels = tuple(WORKERS)
        processes = self.concurrent(labels, "claim")
        claims = [self.observe(label, "claim-result", p) for label, p in zip(labels, processes)]
        assert sum(claim is not None for claim in claims) == 1
        winner = 0 if claims[0] is not None else 1
        loser = 1 - winner
        original = claims[winner]
        assert original["run"] == receipts[0]["run"]
        assert original["worker"] == WORKERS[labels[winner]][1]
        claim = json.dumps(original)
        self.result(processes[loser])
        self.rust(labels[loser], "foreign", CLAIM=claim)
        docker("stop", "-t", "0", self.name(labels[winner]))
        _, _ = processes[winner].communicate(timeout=8)
        assert processes[winner].returncode != 0
        takeover = self.rust(labels[loser], "takeover", CLAIM=claim)
        docker("start", self.name(labels[winner]))
        self.rust(labels[winner], "stale", CLAIM=claim)
        terminal = self.rust("coord-a", "audit", RUN=original["run"])

        active = self.launch("coord-a", "interrupt")
        self.observe("coord-a", "partition-ready", active)
        docker("network", "disconnect", self.network, self.name("coord-a"))
        self.signal("coord-a", "partition-cut")
        self.observe("coord-a", "partition-observed", active)
        docker("network", "connect", self.network, self.name("coord-a"))
        self.signal("coord-a", "partition-restored")
        route = self.result(active)
        database = self.name("db")
        docker("kill", database)
        docker("start", database)
        self.wait_database()
        database_recovery = self.rust("coord-a", "database-recovered", RUN=original["run"])
        self.rust("broker-a", "case-drain", LIMIT=2)
        capacity = exercise_capacity(
            "container-capacity",
            lambda mode, **parameters: self.rust("coord-a", mode, **parameters),
            lambda mode, **parameters: self.rust("broker-a", mode, **parameters),
            lambda action, **parameters: self.rust(
                "coord-b", {"full": "case-capacity", "resumed": "case-submit"}[action], **parameters),
        )
        version = self.psql("SHOW server_version;")
        print(json.dumps({"scope": "single-host multi-container", "postgres": version,
                          "namespaces": 5, "concurrent_receipt": True, "privileges": privilege,
                          "takeover": {"original_epoch": original["epoch"], "replacement_epoch": takeover["epoch"]},
                          "terminal": terminal, "route": route, "database_recovery": database_recovery,
                          "capacity": capacity}))

    def close(self):
        if self.containers:
            result = docker("rm", "-f", "-v", *self.containers, check=False)
            remaining = [name for name in self.containers
                         if docker("container", "inspect", name, check=False).returncode == 0]
            if remaining:
                raise RuntimeError(result.stderr.decode())
        docker("network", "rm", self.network, check=False)
        if docker("network", "inspect", self.network, check=False).returncode == 0:
            raise RuntimeError("private fixture network was not removed")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--offline", action="store_true", help="Use pre-cached Cargo and Docker artifacts")
    args = parser.parse_args()
    try:
        if docker("image", "inspect", IMAGE, check=False).returncode:
            if args.offline:
                parser.error("the pinned postgres image is not cached")
            subprocess.run(["docker", "pull", IMAGE], check=True, timeout=90)
        with TemporaryDirectory(prefix="reddington-pg-container-") as directory:
            root = Path(directory)
            certificates(root)
            runtime, loader = executable(root, args.offline)
            lab = Lab(root, runtime, loader)
            try:
                lab.setup()
                lab.exercise()
            finally:
                lab.close()
    except subprocess.CalledProcessError as error:
        raise SystemExit(error.stderr.decode().strip() if error.stderr else "fixture command failed") from None


if __name__ == "__main__":
    main()
