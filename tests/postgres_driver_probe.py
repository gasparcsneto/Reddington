"""Run the external Rust driver fixture against one disposable Unix-socket cluster."""

import argparse
import json
from pathlib import Path
import subprocess

from postgres_queue_probe import server


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--driver-binary', type=Path, required=True)
    parser.add_argument('--bin-dir', type=Path, required=True)
    args = parser.parse_args()
    with server(args.bin_dir.resolve()) as (connection, _):
        parameters = [connection[connection.index(flag) + 1] for flag in ('-h', '-p', '-U', '-d')]
        result = subprocess.run([args.driver_binary.resolve(), *parameters], check=True,
                                capture_output=True, text=True, timeout=15)
        proof = json.loads(result.stdout)
    assert proof['timed_out_write_preserved_value'] and proof['session_reused_after_timeout']
    print(json.dumps(proof))


if __name__ == '__main__':
    main()
