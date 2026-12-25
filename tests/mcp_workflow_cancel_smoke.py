"""Exercise cancellation with a slow peer in a real Linux Bubblewrap sandbox."""

import argparse
from collections import defaultdict
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
from tempfile import TemporaryDirectory
from time import monotonic, sleep
from unittest.mock import patch

from identity_smoke import auth_file, call, signin
from mcp_workflow_smoke import approve, dispatch, proposal_route, submit
from server_harness import launch

REPO = Path(__file__).resolve().parents[1]
FIXTURE = ("__init__.py", "mcp.py", "mcp_pure.py", "mcp_pure_contract.py", "mcp_pure_peer.py", "stdio.py")
DELAY_SEC = 4
CANCEL_LIMIT_SEC = 1.5
MARKER = "slow-cancellation-check"
PROCESS_NAME = "rd-mcp-slow"


def build_slow_fixture(root):
    """Build a separately pinned test binary. The production checkout is read-only here."""
    source = root / "source"
    source.mkdir()
    for name in ("src", "integrations", "web", "branding", "studio"):
        shutil.copytree(REPO / name, source / name, ignore=shutil.ignore_patterns("__pycache__"))
    for name in ("Cargo.toml", "Cargo.lock", "rust-toolchain.toml"):
        shutil.copyfile(REPO / name, source / name)
    peer = source / "integrations/mcp_pure_peer.py"
    code = peer.read_text()
    anchor = '    result = {"preview": text[:limit], "truncated": len(text) > limit}'
    assert code.count(anchor) == 1
    delay = (
        f"    if text == {MARKER!r}:\n"
        "        with open('/proc/self/comm', 'w') as name:\n"
        f"            name.write({PROCESS_NAME!r})\n"
        f"        __import__('time').sleep({DELAY_SEC})\n"
    )
    peer.write_text(code.replace(anchor, delay + anchor))
    bundle = hashlib.sha256(b"reddington:mcp-fixture:v1\n")
    for name in sorted(FIXTURE):
        digest = hashlib.sha256((source / "integrations" / name).read_bytes()).hexdigest()
        bundle.update(f"integrations/{name}\t{digest}\n".encode())
    digest = bundle.hexdigest()
    module = source / "src/mcp_workflow.rs"
    pinned, count = re.subn(r'(const FIXTURE: &str = ")[a-f0-9]{64}(")', rf"\g<1>{digest}\g<2>", module.read_text())
    assert count == 1
    module.write_text(pinned)
    subprocess.run(["cargo", "build", "--locked", "--offline", "--jobs", "2", "--target-dir", str(source / "target")], cwd=source, check=True, timeout=180)
    return source / "target/debug/reddington", digest


def process(pid):
    path = Path(f"/proc/{pid}")
    try:
        stat = (path / "stat").read_text().rsplit(")", 1)[1].split()
        return stat[0], stat[19]
    except (FileNotFoundError, ProcessLookupError):
        return None


def descendants(server):
    children = defaultdict(list)
    for path in Path("/proc").iterdir():
        if not path.name.isdecimal():
            continue
        try:
            stat = (path / "stat").read_text().rsplit(")", 1)[1].split()
        except OSError:
            continue
        children[int(stat[1])].append(int(path.name))
    pending = [server]
    seen = {server}
    while pending:
        for pid in children[pending.pop()]:
            if pid not in seen:
                seen.add(pid)
                pending.append(pid)
    return seen - {server}


def isolated_peer(pid, server):
    try:
        argv = (Path(f"/proc/{pid}") / "cmdline").read_bytes().split(b"\0")
        if argv[:2] != [b"/usr/bin/python3", b"-B"] or not argv[2].endswith(b"/mcp_pure_peer.py"):
            return False

        def pid_depth(process_id):
            status = (Path(f"/proc/{process_id}") / "status").read_text()
            return len(next(line for line in status.splitlines() if line.startswith("NSpid:")).split())
        return (pid_depth(pid) > pid_depth(server)
                and (Path(f"/proc/{pid}") / "comm").read_text().strip() == PROCESS_NAME)
    except (FileNotFoundError, ProcessLookupError):
        return False


def prepare(base, token, digest, text, name):
    doc = json.loads((REPO / "tests/fixtures/workflow-mcp-v2.json").read_text())
    doc["name"] = doc["id"] = name
    mcp = doc["nodes"][1]["mcp"]
    mcp["fixture_sha256"] = digest
    mcp["arguments"]["text"] = text
    call(base, "/api/workflows", token=token, method="POST", status=201, payload={"workflow": doc})
    run = submit(base, token, name)
    proposal = proposal_route(base, token, run)
    return run, proposal, approve(base, token, proposal)["generation"]


def exercise(base, server, token, digest):
    slow, slow_path, slow_grant = prepare(base, token, digest, MARKER, "slow")
    fast, fast_path, fast_grant = prepare(base, token, digest, "fast", "fast")
    with ThreadPoolExecutor(max_workers=1) as worker:
        queued = monotonic()
        future = worker.submit(dispatch, base, token, slow_path, slow_grant, 409)
        deadline = queued + 2.5
        observed = set()
        while monotonic() < deadline:
            tree = descendants(server)
            if any(isolated_peer(pid, server) for pid in tree):
                break
            for pid in tree:
                try:
                    cmd = (Path(f"/proc/{pid}") / "comm").read_text().strip()
                    observed.add(cmd)
                except (FileNotFoundError, ProcessLookupError):
                    pass
            sleep(.015)
        else:
            view = call(base, f"/api/runs/{slow}", token=token)
            raise AssertionError(f"isolated MCP peer did not start: {view['steps']}, descendants {sorted(observed)}")
        jobs = {pid: identity[1] for pid in tree if (identity := process(pid))}
        assert jobs, "the cancellation test must observe the live process tree"
        dispatch(base, token, fast_path, fast_grant, status=429)
        cancelled = monotonic()
        call(base, f"/api/runs/{slow}/cancel", token=token, method="POST", payload={})
        while monotonic() < cancelled + CANCEL_LIMIT_SEC:
            alive = any(
                observation[0] != "Z" and observation[1] == start
                for pid, start in jobs.items() if (observation := process(pid))
            )
            if not alive:
                break
            sleep(.01)
        else:
            raise AssertionError("an isolated MCP process remained live past the cancellation limit")
        elapsed_ms = (monotonic() - cancelled) * 1000
        future.result(timeout=CANCEL_LIMIT_SEC)
        assert monotonic() - cancelled < CANCEL_LIMIT_SEC, "dispatch did not release the slot in time"
        dispatch(base, token, fast_path, fast_grant)

    remaining = queued + DELAY_SEC + .2 - monotonic()
    if remaining > 0:
        sleep(remaining)
    cancelled = call(base, f"/api/runs/{slow}", token=token)
    assert cancelled["state"] == "cancelled"
    assert "preview" not in cancelled["output"]
    events = call(base, f"/api/runs/{slow}/events", token=token)
    assert sum(event["kind"] == "step.mcp_reserved" for event in events) == 1
    assert not any(event["kind"] == "step.succeeded" and event["node_id"] == "preview" for event in events)
    assert call(base, f"/api/runs/{fast}", token=token)["state"] == "succeeded"
    print(f"Real MCP cancellation: {elapsed_ms:.1f} ms to stop all {len(jobs)} observed processes, slot reused, no late output.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--require-sandbox", action="store_true")
    opts = parser.parse_args()
    with TemporaryDirectory(prefix="reddington-mcp-cancellation-") as tmp, patch.dict(os.environ):
        root = Path(tmp)
        binary, digest = build_slow_fixture(root)
        auth = root / "auth.json"
        tokens = auth_file(auth)
        os.environ.update(REDDINGTON_AUTH_FILE=str(auth), REDDINGTON_MCP_WORKFLOW="1", TMPDIR=str(root))
        with launch(binary, root / "runs.sqlite", include_pid=True) as (base, pid):
            operator = signin(base, "operator", tokens["operator"])
            if call(base, "/api/mcp/workflow", token=operator) is None:
                dispatch(base, operator, "/api/runs/1/steps/preview/mcp-approval", 0, status=403)
                assert not opts.require_sandbox, "real sandbox required for MCP process cancellation verification"
                print("Real MCP cancellation unverified — sandbox unavailable and dispatch denied.")
            else:
                exercise(base, pid, operator, digest)


if __name__ == "__main__":
    main()
