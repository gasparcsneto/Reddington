"""Exercise multiple selection with real browser pointer and keyboard events."""
import json
import os
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_release_e2e import post, review_flows


def main():
    binary = test_binary()
    with TemporaryDirectory() as tmp:
        with launch(binary, Path(tmp) / "selection.sqlite") as base:
            for document in review_flows():
                post(base, "/api/workflows", document)
            subprocess.run(
                ["node", str(Path(__file__).resolve().parent / "e2e" / "phase94_multi_selection.cjs")],
                check=True, timeout=90, env={**os.environ, "REDDINGTON_SELECTION_BASE": base},
            )


if __name__ == "__main__":
    main()
