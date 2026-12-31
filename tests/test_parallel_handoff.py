"""The serial GitHub handoff must leave a parallel ledger intact."""

from contextlib import closing
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest

from rades import handoff


ROOT = Path(__file__).resolve().parents[1]


class SerialHandoffSchema(unittest.TestCase):
    def test_handoff_schema_still_initializes_an_empty_serial_database(self):
        with TemporaryDirectory() as folder, closing(handoff.connect(Path(folder) / "serial.sqlite")) as db:
            handoff.init_serial_claim_schema(db)
            names = {row[0] for row in db.execute("SELECT name FROM sqlite_master")}
            self.assertIn("one_running_task", names)
            self.assertIn("dispatch_intent", names)

    def test_handoff_refuses_a_parallel_database_before_adding_serial_objects(self):
        with TemporaryDirectory() as folder:
            path = Path(folder) / "parallel.sqlite"
            subprocess.run([
                sys.executable, "-B", "-m", "rades.parallel", "--db", str(path), "init",
                str(ROOT / "docs/rades/studio-parallel-pilot-plan.json"),
            ], cwd=ROOT, capture_output=True, check=True, timeout=10)
            with closing(handoff.connect(path)) as db:
                names = {row[0] for row in db.execute("SELECT name FROM sqlite_master")}
                with self.assertRaises(ValueError):
                    handoff.init_serial_claim_schema(db)
                self.assertNotIn("one_running_task", names)
                self.assertEqual(names, {row[0] for row in db.execute("SELECT name FROM sqlite_master")})


if __name__ == "__main__":
    unittest.main()
