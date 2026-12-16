"""Test the opt-in Rust adapter against a fresh PostgreSQL socket fixture."""

import argparse
import os
from pathlib import Path
import subprocess

from postgres_queue_probe import server


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--bin-dir', type=Path, required=True)
    parser.add_argument('--contract', choices=('admission', 'leases', 'queue', 'workers'), default='admission')
    args = parser.parse_args()
    with server(args.bin_dir.resolve()) as (connection, _):
        parameters = [connection[connection.index(flag) + 1] for flag in ('-h', '-p', '-U', '-d')]
        names = ('SOCKET', 'PORT', 'ROLE', 'DATABASE')
        env = {
            **os.environ,
            **{f'REDDINGTON_TEST_PG_{name}': value for name, value in zip(names, parameters)},
        }
        contract = f'postgres_pure_{args.contract}_contract'
        if args.contract == 'workers':
            contract = f'postgres_workers::{contract}'
        subprocess.run(
            ['cargo', 'test', '--locked', '--offline', '--features', 'postgres-experimental',
             '--test', 'postgres_pure_admission', '--', '--ignored', '--exact',
             contract, '--nocapture'],
            env=env,
            check=True,
            timeout=180,
        )


if __name__ == '__main__':
    main()
