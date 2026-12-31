"""Run the local Phase 0 smokes with a checkpoint for the exact candidate."""

import argparse
from contextlib import closing, contextmanager
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import signal
import sqlite3
import subprocess
import sys

from rades.ledger import MAX_ATTEMPTS, canonical, digest


WORKFLOW = Path(".github/workflows/phase-0.yml")
CASE_TIMEOUT = 230
INVOCATION = re.compile(r"\s*(?:run:\s+)?python3 (tests/[a-zA-Z0-9_]+\.py)( --browser)?")
SCHEMA = """
CREATE TABLE IF NOT EXISTS attempt (
    position INTEGER NOT NULL,
    number INTEGER NOT NULL,
    status INTEGER NOT NULL,
    hypothesis TEXT NOT NULL,
    PRIMARY KEY (position, number)
);
"""


def file_digest(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def smoke_plan(workflow):
    cases = []
    for line in workflow.splitlines():
        match = INVOCATION.fullmatch(line)
        if match and (match[1].endswith("_smoke.py") or match[1] == "tests/studio_release_e2e.py"):
            cases.append((match[1], "--browser") if match[2] else (match[1],))
    if not cases:
        raise ValueError("The reviewed workflow contains no unprivileged smoke invocations")
    return cases


def git(*arguments, cwd):
    return subprocess.check_output(["git", *arguments], cwd=cwd, text=True).strip()


def require_checkout(root, sha):
    if git("rev-parse", "HEAD", cwd=root) != sha or git("status", "--porcelain", cwd=root):
        raise ValueError("Validation requires the exact commit in a clean worktree")


@contextmanager
def exclusive(path):
    import fcntl

    with path.open("a+b") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError as error:
            raise ValueError("Another executor still owns this validation") from error
        yield lock.fileno()


def pin_binary(binary, snapshot, checksum):
    if not snapshot.exists():
        temporary = snapshot.with_suffix(".copy")
        try:
            shutil.copy2(binary, temporary)
            if file_digest(temporary) != checksum:
                raise ValueError("The supplied binary changed while it was copied")
            temporary.chmod(0o500)
            temporary.replace(snapshot)
        finally:
            temporary.unlink(missing_ok=True)
    if file_digest(snapshot) != checksum:
        raise ValueError("The checkpoint binary has changed")


def execute_case(case, root, binary, lock, timeout=CASE_TIMEOUT):
    command = [sys.executable, "-B", *case]
    # The child holds the lock if the supervising process dies first.
    child = subprocess.Popen(command, cwd=root, start_new_session=True, pass_fds=(lock,),
                             env={**os.environ, "REDDINGTON_TEST_BIN": str(binary)})
    try:
        return child.wait(timeout=timeout)
    except subprocess.TimeoutExpired:
        return 124
    finally:
        if child.poll() is None:
            try:
                os.killpg(child.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            child.wait()


def qualify(root, binary, sha, directory, retry):
    require_checkout(root, sha)
    workflow = (root / WORKFLOW).read_text()
    cases = smoke_plan(workflow)
    tests = root / "tests"
    for path, *_ in cases:
        test = root / path
        if not test.is_file() or test.resolve().parent != tests:
            raise ValueError(f"Unsafe smoke test path: {path}")
    checksum = file_digest(binary)
    identity = {"head": sha, "binary": checksum, "workflow": digest(workflow), "cases": cases}
    checkpoint_id = digest(canonical(identity))
    checkpoint = directory / checkpoint_id
    checkpoint.mkdir(parents=True, exist_ok=True, mode=0o700)
    with exclusive(checkpoint / "run.lock") as lock:
        require_checkout(root, sha)
        snapshot = checkpoint / "reddington"
        pin_binary(binary, snapshot, checksum)
        print(json.dumps({"checkpoint": checkpoint_id, "head": sha, "binary": checksum}), flush=True)
        with closing(sqlite3.connect(checkpoint / "results.sqlite")) as db:
            db.executescript(SCHEMA)
            statuses = []
            for index, case in enumerate(cases, start=1):
                rows = db.execute(
                    "SELECT status,hypothesis FROM attempt WHERE position=? ORDER BY number", (index,),
                ).fetchall()
                if rows and (rows[-1][0] == 0 or not retry or len(rows) >= MAX_ATTEMPTS
                             or any(hypothesis == retry for _, hypothesis in rows)):
                    statuses.append(rows[-1][0])
                    continue
                print(f"[{index}/{len(cases)}] {' '.join(case)}", flush=True)
                status = execute_case(case, root, snapshot, lock)
                require_checkout(root, sha)
                with db:
                    db.execute("INSERT INTO attempt VALUES (?,?,?,?)",
                               (index, len(rows) + 1, status, retry or ""))
                statuses.append(status)
            require_checkout(root, sha)
            if file_digest(snapshot) != checksum:
                raise ValueError("The checkpoint binary changed during validation")
    return {"checkpoint": checkpoint_id, "head": sha, "binary": checksum, "workflow": identity["workflow"],
            "planned": len(cases), "passed": statuses.count(0),
            "failures": [{"test": " ".join(case), "status": status}
                         for case, status in zip(cases, statuses) if status != 0]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sha", required=True, help="40-character candidate commit SHA")
    parser.add_argument("--binary", type=Path, default=Path("target/debug/reddington"))
    parser.add_argument("--checkpoint-dir", type=Path,
                        default=Path(".rades/studio-smoke-checkpoints"))
    parser.add_argument("--retry-failed", metavar="HYPOTHESIS")
    args = parser.parse_args()
    if not re.fullmatch(r"[0-9a-f]{40}", args.sha):
        parser.error("Provide the full candidate SHA")
    retry = (args.retry_failed or "").strip()
    if args.retry_failed is not None and not retry:
        parser.error("Provide the corrective hypothesis for another attempt")
    os.umask(0o077)
    try:
        root = Path(git("rev-parse", "--show-toplevel", cwd=Path.cwd())).resolve()
        report = qualify(root, args.binary.resolve(), args.sha, args.checkpoint_dir.resolve(), retry)
    except (OSError, ValueError, sqlite3.Error, subprocess.CalledProcessError) as error:
        parser.exit(2, f"Smoke validation: {error}\n")
    print(json.dumps(report))
    return 1 if report["failures"] else 0


if __name__ == "__main__":
    sys.exit(main())
