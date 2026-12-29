"""Own a stdio MCP peer's process group while its helper is alive.

The helper writes one bounded configuration to a private control pipe and
is its only writer thereafter; this process reads EOF if
the helper dies. The peer receives its original protocol stdin/stdout but
neither control nor readiness descriptor. This is process-group cleanup,
not sandboxing: a peer that escapes or kills the guard is not confined.
"""
import json
import os
import select
import signal
import subprocess
import sys


MAX_CONFIG = 2 * 1024 * 1024


def configuration(control):
    raw = bytearray()
    while len(raw) <= MAX_CONFIG:
        block = os.read(control, min(65536, MAX_CONFIG + 1 - len(raw)))
        if not block:
            return None
        raw.extend(block)
        if len(raw) > MAX_CONFIG:
            return None
        if b"\n" in block:
            if not raw.endswith(b"\n") or raw.count(b"\n") != 1:
                return None
            return json.loads(raw)
    return None


def supervise(control, ready):
    # Never signal a group we did not create. The caller starts a new session
    # with this process as the leader, independently of the server's group.
    if os.getpid() != os.getpgrp():
        return 1
    group = os.getpgrp()
    # TERM reaches the peer directly; keep the guard alive to observe EOF
    # until the last group signal. A caught handler, not SIG_IGN, resets on
    # exec, so the peer does not inherit ignored TERM.
    signal.signal(signal.SIGTERM, lambda *_: None)
    os.set_inheritable(control, False)
    os.set_inheritable(ready, False)
    peer = None
    try:
        # A writer that died during configuration starts no peer. The
        # original argv and environment reach the peer without guard locale
        # coercion or extra variables; no values go in the guard's argv/env.
        config = configuration(control)
        if config is None or select.select([control], [], [], 0)[0]:
            return 0
        try:
            peer = subprocess.Popen(config["command"], env=config["env"], close_fds=True)  # noqa: S603
        except (OSError, ValueError):
            os.write(ready, b"0")
            return 1
        os.write(ready, b"1")
        os.close(ready)
        ready = None
        # The guard must not keep the peer's protocol pipes open.
        os.close(0)
        os.close(1)
        while True:
            # There are no more control messages; readability means the
            # writer has closed, or an invalid writer requires termination.
            if select.select([control], [], [], 0.02)[0]:
                break
            if peer.poll() is not None:
                break
    finally:
        if peer is not None:
            # Includes this guard, whose live PID reserves the group ID.
            # On helper death this is deliberately immediate.
            os.killpg(group, signal.SIGKILL)
        if ready is not None:
            os.close(ready)
        os.close(control)
    return 0


if __name__ == "__main__":
    sys.exit(supervise(int(sys.argv[1]), int(sys.argv[2])))
