"""Test the opt-in Rust adapter against a fresh PostgreSQL socket fixture."""

import argparse
import os
import re
from pathlib import Path
import signal
import subprocess
from time import monotonic, sleep

from postgres_queue_probe import server


def configure_authority(connection, restart, socket, owner):
    assert re.fullmatch(r'[A-Za-z_][A-Za-z0-9_-]*', owner)
    data = Path(socket).parent / 'data'
    roles = ('rdd_migration', 'rdd_coordinator', 'rdd_worker', 'rdd_worker_second')
    with Path(__file__).with_name('fixtures').joinpath('postgres_authority.sql').open() as sql:
        subprocess.run(connection, stdin=sql, check=True, timeout=10)
    # All roles are mapped to this test UID solely inside the disposable peer fixture.
    (data / 'pg_ident.conf').write_text(
        '\n'.join(f'authority_fixture {owner} {role}' for role in (owner, *roles)) + '\n'
    )
    (data / 'pg_hba.conf').write_text('local all all peer map=authority_fixture\n')
    restart()


def run_authority_recovery(command, env, socket, restart):
    root = Path(socket).parent
    with subprocess.Popen(command, env=env, start_new_session=True) as probe:
        def await_marker(name, timeout):
            deadline = monotonic() + timeout
            while not (root / name).exists():
                if probe.poll() is not None:
                    raise RuntimeError(f'recovery fixture exited before {name}')
                if monotonic() >= deadline:
                    raise TimeoutError(f'recovery fixture did not reach {name}')
                sleep(0.02)

        def inspect_outage():
            (root / 'authority-db-offline').touch()
            await_marker('authority-outage-observed', 10)

        try:
            await_marker('authority-lease-ready', 90)
            restart(inspect_outage)
            (root / 'authority-db-online').touch()
            if probe.wait(timeout=20):
                raise subprocess.CalledProcessError(probe.returncode, command)
        finally:
            if probe.poll() is None:
                try:
                    os.killpg(probe.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                probe.wait(timeout=10)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--bin-dir', type=Path, required=True)
    parser.add_argument('--contract', choices=('admission', 'leases', 'queue', 'workers', 'authority', 'identity', 'recovery'), default='admission')
    args = parser.parse_args()
    with server(args.bin_dir.resolve()) as (connection, restart):
        parameters = [connection[connection.index(flag) + 1] for flag in ('-h', '-p', '-U', '-d')]
        names = ('SOCKET', 'PORT', 'ROLE', 'DATABASE')
        env = {
            **os.environ,
            **{f'REDDINGTON_TEST_PG_{name}': value for name, value in zip(names, parameters)},
        }
        contract = f'postgres_pure_{args.contract}_contract'
        if args.contract == 'workers':
            contract = f'postgres_workers::{contract}'
        if args.contract in ('authority', 'identity', 'recovery'):
            configure_authority(connection, restart, parameters[0], parameters[2])
            contract = f'postgres_authority::{contract}'
        command = ['cargo', 'test', '--locked', '--offline', '--features', 'postgres-experimental',
                   '--test', 'postgres_pure_admission', '--', '--ignored', '--exact',
                   contract, '--nocapture']
        if args.contract == 'recovery':
            run_authority_recovery(command, env, parameters[0], restart)
        else:
            subprocess.run(command, env=env, check=True, timeout=180)


if __name__ == '__main__':
    main()
