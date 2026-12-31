"""Validate local smoke recovery without running product or network services."""

from contextlib import closing, redirect_stdout
import io
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
from tempfile import TemporaryDirectory
import time
import unittest
from unittest.mock import patch

from rades import smoke_checkpoint as smoke


WORKFLOW = """
          python3 tests/first_smoke.py
          python3 tests/second_smoke.py --browser
          sudo -n python3 tests/privileged_smoke.py
          python3 tests/refused_smoke.py && echo unexpected
          python3 tests/helper.py
"""


@unittest.skipUnless(os.name == "posix", "The Cloud validation runner uses POSIX locks")
class SmokeCheckpointTest(unittest.TestCase):
    def setUp(self):
        temporary = TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.folder = Path(temporary.name).resolve()
        self.root = self.folder / "checkout"
        self.root.mkdir()
        (self.root / smoke.WORKFLOW).parent.mkdir(parents=True)
        (self.root / smoke.WORKFLOW).write_text(WORKFLOW)
        (self.root / "tests").mkdir()
        for label in ("first", "second"):
            (self.root / "tests" / f"{label}_smoke.py").write_text(
                'import os\nfrom pathlib import Path\n'
                'assert Path(os.environ["REDDINGTON_TEST_BIN"]).read_bytes() == b"binary-one"\n',
            )
        self.git("init", "-q")
        self.git("add", ".")
        self.git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.test", "-c", "commit.gpgsign=false",
                 "commit", "-qm", "Validation fixture")
        self.sha = self.git("rev-parse", "HEAD")
        self.binary = self.folder / "built-reddington"
        self.binary.write_bytes(b"binary-one")
        self.checkpoint = self.folder / "checkpoints"

    def git(self, *args):
        return subprocess.check_output(["git", *args], cwd=self.root, text=True).strip()

    def run_validation(self, retry=""):
        with redirect_stdout(io.StringIO()):
            return smoke.qualify(self.root, self.binary, self.sha, self.checkpoint, retry)

    def test_plan_uses_only_literal_unprivileged_smokes(self):
        self.assertEqual(smoke.smoke_plan(WORKFLOW), [
            ("tests/first_smoke.py",), ("tests/second_smoke.py", "--browser"),
        ])

    def test_process_interruption_retains_completed_cases_and_child_ownership(self):
        release = self.folder / "release-second"
        for label in ("first", "second"):
            common = f"from pathlib import Path\nwith Path({str(self.folder / label)!r}).open('a') as marker: marker.write('run\\n')\n"
            waiting = (f"import time\nlimit = time.monotonic() + 10\n"
                       f"while not Path({str(release)!r}).exists():\n"
                       "    assert time.monotonic() < limit\n    time.sleep(0.02)\n")
            (self.root / "tests" / f"{label}_smoke.py").write_text(common + (waiting if label == "second" else ""))
        self.git("add", "tests")
        self.git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.test", "-c", "commit.gpgsign=false",
                 "commit", "-qm", "Process interruption fixture")
        self.sha = self.git("rev-parse", "HEAD")
        command = [sys.executable, "-B", "-m", "rades.smoke_checkpoint", "--sha", self.sha,
                   "--binary", str(self.binary), "--checkpoint-dir", str(self.checkpoint)]
        environment = {**os.environ, "PYTHONPATH": str(Path(smoke.__file__).resolve().parent.parent)}
        with subprocess.Popen(command, cwd=self.root, env=environment, stdout=subprocess.DEVNULL,
                              stderr=subprocess.DEVNULL) as first_runner:
            try:
                deadline = time.monotonic() + 5
                while not (self.folder / "second").exists() and time.monotonic() < deadline:
                    time.sleep(0.02)
                self.assertTrue((self.folder / "second").exists())
                first_runner.kill()
                first_runner.wait(timeout=5)
                competing = subprocess.run(command, cwd=self.root, env=environment, capture_output=True,
                                           text=True, timeout=5)
                self.assertEqual(competing.returncode, 2)
                self.assertIn("Another executor still owns", competing.stderr)
            finally:
                release.touch()
                if first_runner.poll() is None:
                    first_runner.terminate()
                    first_runner.wait(timeout=5)

        lock = next(self.checkpoint.glob("*/run.lock"))
        deadline = time.monotonic() + 5
        while True:
            try:
                with smoke.exclusive(lock):
                    break
            except ValueError:
                if time.monotonic() >= deadline:
                    raise
                time.sleep(0.02)
        resumed = subprocess.run(command, cwd=self.root, env=environment, capture_output=True,
                                 text=True, timeout=5, check=True)
        self.assertEqual(json.loads(resumed.stdout.splitlines()[-1])["passed"], 2)
        self.assertEqual((self.folder / "first").read_text().splitlines(), ["run"])
        self.assertEqual((self.folder / "second").read_text().splitlines(), ["run", "run"])

    def test_changed_binary_gets_no_existing_passes_and_dirty_checkout_refuses(self):
        first = self.run_validation()
        self.binary.write_bytes(b"another-binary")
        with patch.object(smoke, "execute_case", return_value=0) as execute:
            second = self.run_validation()
        self.assertNotEqual(first["binary"], second["binary"])
        self.assertEqual(execute.call_count, 2)
        self.assertEqual(len(list(self.checkpoint.iterdir())), 2)
        (self.root / "new-file").touch()
        with self.assertRaisesRegex(ValueError, "exact commit"):
            self.run_validation()

    def test_failures_require_a_distinct_hypothesis_and_stay_bounded(self):
        with patch.object(smoke, "execute_case", side_effect=[0, 124, 1, 1]) as execute:
            self.assertEqual(self.run_validation()["failures"][0]["status"], 124)
            self.assertEqual(self.run_validation()["passed"], 1)
            self.run_validation("restart the isolated helper")
            self.run_validation("restart the isolated helper")
            self.run_validation("correct the local fixture")
            self.run_validation("a fourth attempt must never run")
        self.assertEqual(execute.call_count, 4)
        with closing(sqlite3.connect(next(self.checkpoint.glob("*/results.sqlite")))) as conn:
            self.assertEqual(conn.execute("SELECT count(*) FROM attempt WHERE position=2").fetchone()[0], 3)

    def test_a_second_executor_cannot_enter_the_same_checkpoint(self):
        lock = self.folder / "run.lock"
        with smoke.exclusive(lock), self.assertRaisesRegex(ValueError, "Another executor"):
            with smoke.exclusive(lock):
                self.fail("The lock was granted twice")
        with smoke.exclusive(lock):
            pass

    def test_replacing_the_build_does_not_change_the_binary_in_use(self):
        execute_unpatched = smoke.execute_case

        def execute(case, root, snapshot, lock):
            self.binary.write_bytes(b"another-binary")
            return execute_unpatched(case, root, snapshot, lock)

        with patch.object(smoke, "execute_case", side_effect=execute):
            self.assertEqual(self.run_validation()["passed"], 2)


if __name__ == "__main__":
    unittest.main()
