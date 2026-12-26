"""Subprocess helpers for local product checks."""
from contextlib import contextmanager
import os
from pathlib import Path
import re
import selectors
import subprocess


def max_schema():
    """The newest workflow schema the runtime reads, as the source declares it."""
    model = (Path(__file__).resolve().parents[1] / "src" / "model.rs").read_text()
    return int(re.search(r"pub const MAX_SCHEMA: u32 = (\d+);", model).group(1))


def test_binary():
    return Path(os.environ.get("REDDINGTON_TEST_BIN", "target/debug/reddington")).resolve()


@contextmanager
def launch(binary, db_path, command=(), worker_mode="local", include_pid=False, stderr=None):
    environment = {**os.environ, "REDDINGTON_ADDR":"127.0.0.1:0",
                   "REDDINGTON_DB":str(db_path), "REDDINGTON_WORKER":worker_mode}
    process = subprocess.Popen([str(binary), *command], stdout=subprocess.PIPE, stderr=stderr, text=True, env=environment)
    try:
        with selectors.DefaultSelector() as ready:
            ready.register(process.stdout, selectors.EVENT_READ)
            if not ready.select(timeout=10):
                raise TimeoutError("local process did not announce readiness")
            line = process.stdout.readline().strip()
        expected = "Reddington worker local-" if command else "Reddington http://127.0.0.1:"
        assert line.startswith(expected), line
        address = line.rsplit(" ", 1)[-1]
        yield (address, process.pid) if include_pid else address
    finally:
        if process.poll() is None:
            process.terminate()
        try:
            process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()
        process.stdout.close()
