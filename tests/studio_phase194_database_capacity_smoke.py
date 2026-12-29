"""Measure the temporary SQLite filesystem via the real API and doctor."""

import json
import os
from pathlib import Path
import re
import subprocess
import sys
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase175_wait_resume_smoke import call
from studio_phase178_doctor_smoke import doctor

MIB = 1024 * 1024


def check_capacity(path, report):
    row, = [check for check in report["checks"] if check["name"] == "database_capacity"]
    assert row["ok"] is True and str(path) not in row["detail"], row
    if not hasattr(os, "statvfs"):
        assert row["level"] == "skipped", row
        return row
    expected = os.statvfs(path)
    observed = re.match(r"^(\d+) MiB available on the SQLite filesystem", row["detail"])
    assert observed, row
    measured = int(observed[1])
    assert abs(measured - expected.f_bavail * expected.f_frsize // MIB) <= 32, row
    assert row["level"] == ("warning" if measured < 64 else "ok"), row
    assert ("fix" in row) == (row["level"] == "warning"), row
    return row


def main():
    binary = test_binary()
    with TemporaryDirectory(prefix="reddington-capacity-") as folder:
        path = Path(folder) / "studio volume.sqlite"
        with launch(binary, path) as base:
            report = call(base, "/api/system/self-check", method="POST", payload={})
            assert report["ok"], report
            row = check_capacity(path, report)
            raw, _ = doctor(binary, path, "--json")
            assert check_capacity(path, json.loads(raw))["level"] == row["level"]
            if "--browser" in sys.argv:
                config = {"base": base, "level": row["level"]}
                subprocess.run(["node", str(Path(__file__).parent / "e2e" / "phase194_database_capacity.cjs")],
                               check=True, timeout=75, env={**os.environ, "REDDINGTON_PHASE194": json.dumps(config)})
    print(json.dumps({"studio_phase194_database_capacity": "passed", "browser": "--browser" in sys.argv}))


if __name__ == "__main__":
    main()
