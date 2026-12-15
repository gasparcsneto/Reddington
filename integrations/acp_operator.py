"""Opt-in local Hermes ACP CLI with pinned artifacts and a governed slot."""

import argparse
import http.client
import json
import os
from pathlib import Path
from select import select
import shutil
import subprocess
import sys
from time import monotonic, sleep

from integrations.acp_broker import MAX_OUTPUT_TOKENS, TURN_SECONDS, UnixBackend
from integrations.acp_capsule import MAX_INPUT, MAX_OUTPUT, MAX_TEXT_EVENT
from integrations.acp_manifest import load_bundle
from integrations.acp_supervision import Unavailable, check_delegation, check_storage, reserve
from integrations.stdio import ProtocolError, parse_json, sandbox_command

SOURCE = Path(__file__).resolve().parents[1]
CHILD_IMPORT = "import runpy,sys;sys.path.insert(0,sys.argv.pop(1));runpy.run_module(sys.argv.pop(1),run_name='__main__')"


def deadline_left(deadline):
    left = deadline - monotonic()
    if left <= 0:
        raise Unavailable("operator_deadline")
    return left


def read_ready(fd, size, deadline):
    if not select([fd], [], [], deadline_left(deadline))[0]:
        raise Unavailable("operator_deadline")
    return os.read(fd, size)


def read_prompt(source, deadline):
    value = bytearray()
    while True:
        chunk = read_ready(source.fileno(), MAX_INPUT + 1 - len(value), deadline)
        if not chunk:
            break
        value.extend(chunk)
        if len(value) > MAX_INPUT:
            raise Unavailable("operator_input")
    try:
        prompt = value.decode("utf-8")
    except UnicodeError:
        raise Unavailable("operator_input") from None
    if not prompt.strip():
        raise Unavailable("operator_input")
    return prompt


def records(stream, deadline):
    pending = bytearray()
    while True:
        chunk = read_ready(stream.fileno(), 4096, deadline)
        if not chunk:
            if pending:
                raise Unavailable("operator_protocol")
            return
        pending.extend(chunk)
        while b"\n" in pending:
            line, _, pending = pending.partition(b"\n")
            if len(line) > MAX_TEXT_EVENT:
                raise Unavailable("operator_protocol")
            value = parse_json(line)
            if not isinstance(value, dict):
                raise Unavailable("operator_protocol")
            yield value
        if len(pending) > MAX_TEXT_EVENT:
            raise Unavailable("operator_protocol")


def send_prompt(stream, text, deadline):
    data = json.dumps({"input": text}, ensure_ascii=False, separators=(",", ":")).encode() + b"\n"
    fd = stream.fileno()
    os.set_blocking(fd, False)
    while data:
        if not select([], [fd], [], deadline_left(deadline))[1]:
            raise Unavailable("operator_deadline")
        try:
            data = data[os.write(fd, data):]
        except BlockingIOError:
            continue
    stream.close()


def module_command(python, root, module, *arguments):
    return [str(python), "-I", "-c", CHILD_IMPORT, str(root), module, *map(str, arguments)]


def wait_socket(path, child, deadline, *, health=False):
    while child.poll() is None:
        left = deadline_left(deadline)
        if path.is_socket():
            if not health:
                return
            probe = UnixBackend(str(path), monotonic() + min(.3, left))
            try:
                probe.request("GET", "/health")
                with probe.getresponse() as response:
                    if response.status == 200:
                        return
            except (OSError, http.client.HTTPException):
                pass
            finally:
                probe.finish()
        sleep(min(.05, left))
    raise Unavailable("operator_startup")


def stage_worker(root):
    installed = root / "integrations"
    installed.mkdir(parents=True)
    for name in ("__init__.py", "acp.py", "acp_capsule.py", "acp_relay.py", "stdio.py"):
        shutil.copyfile(SOURCE / "integrations" / name, installed / name)


def bounded_capsule(command, home, runtimes):
    # Specialize the ACP capsule without changing the shared reviewed MCP fixture.
    launch = sandbox_command(command, home, runtimes)
    slot = launch.index("--tmpfs")
    if launch[slot:slot + 2] != ["--tmpfs", "/tmp"]:
        raise Unavailable("operator_mount_scope")
    launch[slot:slot + 2] = ["--bind", str(home / "tmp"), "/tmp"]
    return launch


def worker_result(stream, emit):
    total = 0
    reason = None
    for value in stream:
        if reason is not None:
            raise Unavailable("operator_protocol")
        if value.keys() == {"type", "text"} and value["type"] == "text" and isinstance(value["text"], str):
            total += len(value["text"].encode("utf-8"))
            if total > MAX_OUTPUT:
                raise Unavailable("operator_protocol")
            emit(value)
        elif (value.keys() == {"type", "reason"} and value["type"] == "finished"
              and value["reason"] in ("end_turn", "max_tokens", "cancelled")):
            reason = value["reason"]
        else:
            raise Unavailable("operator_protocol")
    if reason is None:
        raise Unavailable("operator_protocol")
    return reason


def complete(broker, deadline, reason, bundle):
    if broker.wait(timeout=deadline_left(deadline)) != 0:
        raise Unavailable("operator_broker_completion")
    stream = records(broker.stdout, deadline)
    receipt = next(stream, {})
    if receipt.get("status") != "succeeded" or next(stream, None) is not None:
        raise Unavailable("operator_broker_completion")
    if receipt.keys() != {"status", "finish_reason", "usage"} or receipt["finish_reason"] not in ("stop", "length"):
        raise Unavailable("operator_broker_completion")
    usage = receipt["usage"]
    if usage is not None:
        if (not isinstance(usage, dict) or usage.keys() != {"prompt_tokens", "completion_tokens", "total_tokens"}
                or any(type(value) is not int or value < 0 for value in usage.values())
                or usage["completion_tokens"] > MAX_OUTPUT_TOKENS
                or usage["prompt_tokens"] + MAX_OUTPUT_TOKENS > bundle.policy["context_tokens"]
                or usage["total_tokens"] != usage["prompt_tokens"] + usage["completion_tokens"]):
            raise Unavailable("operator_broker_completion")
    return {"type": "finished", "reason": reason, "usage": usage, "manifest_sha256": bundle.digest}


def request_cancel(worker, home):
    if worker.poll() is None:
        try:
            (home / "cancel").touch(mode=0o600)
            worker.wait(timeout=.35)
        except (OSError, subprocess.TimeoutExpired):
            pass  # The reservation reaps the whole tree even without an ACP acknowledgement.


def run_turn(attempt, bundle, source, emit):
    deadline = monotonic() + TURN_SECONDS
    root = attempt.profile
    model_home, hermes_home, broker_home = (root / name for name in ("m", "h", "f"))
    for home in (model_home, hermes_home, broker_home):
        home.mkdir(mode=0o700)
    for home in (model_home, hermes_home):
        (home / "tmp").mkdir(mode=0o700)
    worker_code = root / "w"
    stage_worker(worker_code)
    backend = model_home / "backend.sock"
    front = broker_home / "broker.sock"
    policy_file = root / "policy.json"
    policy_file.write_text(json.dumps(bundle.policy))
    model_files = bundle.root / "model"
    model = [str(model_files / "llama-server"), "--host", "/home/acp/backend.sock",
             "-m", str(model_files / "model.gguf"), "--alias", bundle.policy["model_alias"],
             "-c", str(bundle.policy["context_tokens"]), "-n", str(MAX_OUTPUT_TOKENS),
             "-t", "1", "-ngl", "0", "-np", "1", "--no-context-shift"]
    child = attempt.spawn(bounded_capsule(model, model_home, [model_files]))
    wait_socket(backend, child, deadline, health=True)
    broker = attempt.spawn(module_command(sys.executable, SOURCE, "integrations.acp_broker",
                                         "--listen", front, "--backend", backend, "--policy", policy_file),
                           stdout=subprocess.PIPE)
    wait_socket(front, broker, deadline)
    hermes, python, venv = (bundle.root / name for name in ("hermes", "python", "venv"))
    capsule = module_command("/usr/bin/python3", worker_code, "integrations.acp_capsule",
                             front, hermes, venv, bundle.policy["model_alias"], bundle.policy["context_tokens"])
    worker = attempt.spawn(
        bounded_capsule(capsule, hermes_home, [worker_code, hermes, python, venv, front]),
        stdin=subprocess.PIPE, stdout=subprocess.PIPE,
    )
    try:
        stream = records(worker.stdout, deadline)
        if next(stream, None) != {"type": "ready"}:
            raise Unavailable("operator_startup")
        emit({"type": "ready"})
        send_prompt(worker.stdin, read_prompt(source, deadline), deadline)
        reason = worker_result(stream, emit)
        if worker.wait(timeout=deadline_left(deadline)) != 0:
            raise Unavailable("operator_capsule_completion")
        if reason == "cancelled":
            return {"type": "finished", "reason": reason, "usage": None}
        return complete(broker, deadline, reason, bundle)
    except (KeyboardInterrupt, OSError, ValueError, ProtocolError, Unavailable, subprocess.TimeoutExpired):
        request_cancel(worker, hermes_home)
        raise


def preflight(args):
    check_delegation(args.cgroup)
    check_storage(args.state, args.scratch)
    for system in ("/usr/bin/bwrap", "/usr/bin/python3"):
        if not os.access(system, os.X_OK):
            raise Unavailable("operator_runtime")
    # The generic capsule mounts system runtimes in both namespaces.
    # Keep both private sockets and the model subtree outside those mounts.
    template = sandbox_command(["/usr/bin/true"], args.scratch, [])
    common_mounts = {Path(template[index + 2]).resolve()
                     for index, flag in enumerate(template) if flag == "--ro-bind"}
    for system in common_mounts:
        if any(scope.is_relative_to(system) or system.is_relative_to(scope)
               for scope in (args.bundle.resolve(), args.state, args.scratch)):
            raise Unavailable("operator_mount_scope")
    # Linux AF_UNIX has room for 107 pathname bytes and a terminator.
    longest = args.scratch / ("reddington-acp-" + "0" * 32) / "m" / "backend.sock"
    if len(os.fsencode(longest)) > 107:
        raise Unavailable("operator_socket_path")
    bundle = load_bundle(args.bundle, args.manifest, args.approved_sha256)
    if any(bundle.root.is_relative_to(directory) or directory.is_relative_to(bundle.root)
           for directory in (args.state, args.scratch)):
        raise Unavailable("operator_mount_scope")
    return bundle


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ("cgroup", "state", "scratch", "bundle", "manifest"):
        parser.add_argument(f"--{flag}", required=True, type=Path)
    parser.add_argument("--approved-sha256", required=True)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()

    def emit(record):
        print(json.dumps(record, ensure_ascii=False, separators=(",", ":")), flush=True)

    try:
        bundle = preflight(args)
        if args.check:
            emit({"type": "preflight", "status": "passed", "manifest_sha256": bundle.digest})
            return 0
        with reserve(args.cgroup, args.state, args.scratch) as attempt:
            result = run_turn(attempt, bundle, sys.stdin.buffer, emit)
        emit(result)  # A successful terminal event requires confirmed cleanup.
        return 0
    except Unavailable as error:
        emit({"type": "error", "code": str(error)})
    except KeyboardInterrupt:
        emit({"type": "finished", "reason": "cancelled", "usage": None})
        return 130
    except (OSError, ValueError, ProtocolError, subprocess.TimeoutExpired):
        emit({"type": "error", "code": "operator_unavailable"})
    return 1


if __name__ == "__main__":
    raise SystemExit(main())
