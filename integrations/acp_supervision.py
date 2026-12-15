"""Fail-closed reservation and cleanup for one local ACP process tree."""

import argparse
from contextlib import contextmanager, suppress
import ctypes
import fcntl
import json
import os
from pathlib import Path
import re
import shutil
import signal
import stat
import subprocess
import sys
from tempfile import NamedTemporaryFile
from time import monotonic, sleep
from uuid import uuid4


CGROUP_ROOT = Path("/sys/fs/cgroup")
CONTROLLERS = {"cpu", "memory", "pids"}
LIMITS = {
    "cpu.max": "100000 100000",
    "memory.max": "2147483648",
    "memory.swap.max": "0",
    "pids.max": "64",
}
RUNTIME_BYTES = 64 * 1024 * 1024
CLEANUP_SECONDS = 3
ATTEMPT_NAME = re.compile(r"reddington-acp-[0-9a-f]{32}")


class Unavailable(RuntimeError):
    """A stable, sanitized reason that the local ACP slot cannot be used."""


def check_delegation(path):
    """Check a host-prepared cgroup v2 parent without writing to the host."""
    try:
        if not path.is_absolute() or path.resolve(strict=True) != path or not path.is_relative_to(CGROUP_ROOT):
            raise Unavailable("cgroup_scope")
        info = path.stat()
        if info.st_dev != CGROUP_ROOT.stat().st_dev:
            raise Unavailable("cgroup_scope")
        if os.statvfs(path).f_flag & os.ST_RDONLY:
            raise Unavailable("cgroup_read_only")
        if path == CGROUP_ROOT or info.st_uid != os.geteuid() or info.st_mode & 0o022:
            raise Unavailable("cgroup_not_delegated")
        enabled = set((path / "cgroup.subtree_control").read_text().split())
        if (not CONTROLLERS <= enabled or (path / "cgroup.type").read_text().strip() != "domain"
                or (path / "cgroup.procs").read_text().strip() or not os.access(path, os.W_OK)):
            raise Unavailable("cgroup_not_delegated")
    except Unavailable:
        raise
    except (OSError, RuntimeError):
        raise Unavailable("cgroup_unavailable") from None


def private_directory(path):
    if not path.is_absolute() or path.resolve(strict=True) != path:
        raise Unavailable("private_directory_required")
    info = path.stat()
    if not stat.S_ISDIR(info.st_mode) or info.st_uid != os.geteuid() or info.st_mode & 0o077:
        raise Unavailable("private_directory_required")


def check_storage(state, scratch):
    private_directory(state)
    private_directory(scratch)
    if state.is_relative_to(scratch) or scratch.is_relative_to(state):
        raise Unavailable("separate_storage_required")
    capacity = os.statvfs(scratch)
    if (not 0 < capacity.f_blocks * capacity.f_frsize <= RUNTIME_BYTES
            or capacity.f_flag & os.ST_RDONLY or not shutil.rmtree.avoids_symlink_attacks):
        raise Unavailable("scratch_quota_required")


def sync_directory(path):
    descriptor = os.open(path, os.O_RDONLY | os.O_DIRECTORY)
    try:
        os.fsync(descriptor)
    finally:
        os.close(descriptor)


def save_record(journal, record):
    with NamedTemporaryFile(mode="w", dir=journal.parent, delete=False) as file:
        temporary = Path(file.name)
        try:
            json.dump(record, file, separators=(",", ":"))
            file.flush()
            os.fsync(file.fileno())
            temporary.replace(journal)
            sync_directory(journal.parent)
        finally:
            temporary.unlink(missing_ok=True)


def tree_empty(group):
    events = dict(line.split() for line in (group / "cgroup.events").read_text().splitlines())
    if events.get("populated") not in {"0", "1"}:
        raise Unavailable("cgroup_events_unverified")
    return events["populated"] == "0"


def directory_present(path):
    try:
        mode = path.lstat().st_mode
    except FileNotFoundError:
        return False
    if not stat.S_ISDIR(mode):
        raise Unavailable("cleanup_unverified")
    return True


def seconds_left(deadline):
    remaining = deadline - monotonic()
    if remaining <= 0:
        raise Unavailable("cleanup_timeout")
    return remaining


class Attempt:
    """Start children in the cgroup before their target programs can run."""

    def __init__(self, group, profile):
        self.group = group
        self.profile = profile
        self.children = []
        self.stopping = False

    def prepare(self):
        self.group.mkdir()
        for name, value in LIMITS.items():
            control = self.group / name
            control.write_text(value)
            if " ".join(control.read_text().split()) != value:
                raise Unavailable("cgroup_limits_unverified")
        with (self.group / "cgroup.kill").open("wb"):
            pass
        if not tree_empty(self.group):
            raise Unavailable("cgroup_not_empty")
        self.profile.mkdir(mode=0o700)

    def spawn(self, command, *, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL):
        if self.stopping or not command or not Path(command[0]).is_absolute():
            raise Unavailable("invalid_launch")
        with (self.group / "cgroup.procs").open("wb", buffering=0) as control:
            descriptor = control.fileno()
            child = subprocess.Popen(
                [sys.executable, "-I", "-S", str(Path(__file__).resolve()), "--join", str(descriptor),
                 str(os.getpid()), *command],
                pass_fds=(descriptor,), start_new_session=True, cwd=self.profile,
                env={"PATH": "/usr/bin:/bin"}, bufsize=0, stdin=stdin, stdout=stdout,
                stderr=subprocess.DEVNULL,
            )
            self.children.append(child)
        return child

    def clean(self):
        """Keep the reservation until launchers, descendants and private state are gone."""
        self.stopping = True
        deadline = monotonic() + CLEANUP_SECONDS
        # Freeze admission in the controller and stop launchers that have not joined yet.
        for child in self.children:
            with suppress(ProcessLookupError):
                child.kill()
        group_present = directory_present(self.group)
        if group_present:
            (self.group / "cgroup.kill").write_text("1")
        for child in self.children:
            for stream in (child.stdin, child.stdout, child.stderr):
                if stream is not None:
                    stream.close()
            try:
                child.wait(timeout=seconds_left(deadline))
            except subprocess.TimeoutExpired:
                raise Unavailable("cleanup_timeout") from None
        if group_present:
            while not tree_empty(self.group):
                sleep(min(.025, seconds_left(deadline)))
            self.group.rmdir()
        if directory_present(self.profile):
            shutil.rmtree(self.profile)
        seconds_left(deadline)


def finish(attempt, journal):
    try:
        attempt.clean()
        journal.unlink()
        sync_directory(journal.parent)
    except (OSError, ValueError):
        raise Unavailable("cleanup_unverified") from None


def recover(journal, group_parent, scratch):
    try:
        mode = journal.lstat().st_mode
    except FileNotFoundError:
        return
    if not stat.S_ISREG(mode):
        raise Unavailable("reservation_unverified")
    with journal.open("rb") as file:
        data = file.read(4097)
    if len(data) > 4096:
        raise Unavailable("reservation_unverified")
    try:
        record = json.loads(data)
        name = record["attempt"]
        if (not isinstance(name, str) or not ATTEMPT_NAME.fullmatch(name)
                or record != {"attempt": name, "group_parent": str(group_parent), "scratch": str(scratch)}):
            raise ValueError
    except (KeyError, TypeError, ValueError):
        raise Unavailable("reservation_unverified") from None
    finish(Attempt(group_parent / name, scratch / name), journal)


@contextmanager
def reserve(group_parent, state, scratch):
    """Take an exclusive local slot and reconcile its last private reservation."""
    check_delegation(group_parent)
    check_storage(state, scratch)
    descriptor = os.open(state / "slot.lock", os.O_CREAT | os.O_NOFOLLOW | os.O_RDWR, 0o600)
    with os.fdopen(descriptor, "rb") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise Unavailable("slot_busy") from None

        journal = state / "reservation.json"
        recover(journal, group_parent, scratch)
        name = "reddington-acp-" + uuid4().hex
        attempt = Attempt(group_parent / name, scratch / name)
        save_record(journal, {"attempt": name, "group_parent": str(group_parent), "scratch": str(scratch)})
        try:
            attempt.prepare()
            yield attempt
        finally:
            finish(attempt, journal)


def join_and_exec(descriptor, parent, command):
    """Child entrypoint. No target code may start before the membership write."""
    libc = ctypes.CDLL(None, use_errno=True)
    try:
        # Linux PR_SET_PDEATHSIG also fences an orphaned launcher before exec.
        if libc.prctl(1, signal.SIGKILL, 0, 0, 0) != 0 or os.getppid() != parent:
            return 1
        pid = str(os.getpid()).encode()
        if os.write(descriptor, pid) != len(pid):
            return 1
        os.close(descriptor)
        os.execv(command[0], command)
    except OSError:
        return 1
    return 1


def main():
    if sys.argv[1:2] == ["--join"]:
        return join_and_exec(int(sys.argv[2]), int(sys.argv[3]), sys.argv[4:])
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check-cgroup", type=Path, required=True)
    args = parser.parse_args()
    try:
        check_delegation(args.check_cgroup)
    except Unavailable as error:
        print(json.dumps({"status": "unavailable", "code": str(error)}))
        return 1
    print(json.dumps({"status": "delegation_detected", "controllers": sorted(CONTROLLERS)}))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
