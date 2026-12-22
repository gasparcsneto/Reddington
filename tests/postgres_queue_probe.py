"""Probe a disposable PostgreSQL queue with local peer authentication and no network listener."""

import argparse
from contextlib import ExitStack, contextmanager
import json
import os
from pathlib import Path
import pwd
from queue import Empty, Queue
import subprocess
from tempfile import TemporaryDirectory
from threading import Thread

SCHEMA = """
CREATE TABLE probe_runs (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    workflow text NOT NULL,
    request_key text NOT NULL,
    revision int NOT NULL,
    input_signature text NOT NULL,
    last_event bigint NOT NULL DEFAULT 0,
    UNIQUE(workflow, request_key)
);
CREATE TABLE probe_steps (
    run_id bigint PRIMARY KEY REFERENCES probe_runs(id),
    worker text,
    epoch bigint NOT NULL DEFAULT 0,
    deadline timestamptz,
    result text
);
CREATE TABLE probe_events (
    run_id bigint NOT NULL REFERENCES probe_runs(id),
    event_no bigint NOT NULL,
    kind text NOT NULL,
    PRIMARY KEY(run_id, event_no)
);
INSERT INTO probe_runs(workflow,request_key,revision,input_signature)
    VALUES ('synthetic','run-one',2,'{"sample":1.0}'), ('synthetic','run-two',2,'{"sample":2}');
INSERT INTO probe_steps(run_id) VALUES (1),(2);
"""

CLAIM = """
WITH candidate AS (
    SELECT r.id FROM probe_runs r JOIN probe_steps s ON s.run_id=r.id
    WHERE s.result IS NULL AND (s.worker IS NULL OR s.deadline<=clock_timestamp())
    ORDER BY r.id LIMIT 1 FOR UPDATE OF r SKIP LOCKED
)
UPDATE probe_steps s SET worker='{worker}',epoch=epoch+1,deadline=clock_timestamp()+interval '60 seconds'
FROM candidate c WHERE s.run_id=c.id AND s.result IS NULL
AND (s.worker IS NULL OR s.deadline<=clock_timestamp())
RETURNING s.run_id,s.epoch;
"""

COMPLETE = """
WITH locked AS MATERIALIZED (SELECT id FROM probe_runs WHERE id=1 FOR UPDATE),
    authority AS MATERIALIZED (SELECT id,clock_timestamp() AS now FROM locked)
UPDATE probe_steps s SET result='checkpoint'
FROM authority WHERE s.run_id=authority.id AND s.worker='{worker}' AND s.epoch={epoch}
AND s.deadline>authority.now AND s.result IS NULL RETURNING s.result;
"""

EVENT = """
WITH cursor AS (
    UPDATE probe_runs SET last_event=last_event+1 WHERE id={run} RETURNING id,last_event
)
INSERT INTO probe_events SELECT id,last_event,'{kind}' FROM cursor RETURNING event_no;
"""


def command(*args, **kwargs):
    return subprocess.run([str(arg) for arg in args], check=True, capture_output=True, text=True, timeout=20, **kwargs)


class Client:
    def __init__(self, connection):
        self.process = subprocess.Popen(connection, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                        stderr=subprocess.STDOUT, text=True, bufsize=1)
        self.lines = Queue()
        self.reader = Thread(target=self.read_output, daemon=True)
        self.reader.start()
        self.sequence = 0

    def read_output(self):
        for line in self.process.stdout:
            self.lines.put(line.rstrip('\n'))
        self.lines.put(None)

    def sql(self, sql):
        self.sequence += 1
        marker = f'reddington_probe_{self.sequence}'
        self.process.stdin.write(f'{sql}\n\\echo {marker}\n')
        self.process.stdin.flush()
        rows = []
        while True:
            try:
                line = self.lines.get(timeout=8)
            except Empty as error:
                raise TimeoutError('PostgreSQL probe query did not finish') from error
            if line is None:
                raise RuntimeError('PostgreSQL probe connection stopped: ' + ' '.join(rows))
            if line == marker:
                return rows
            if line:
                rows.append(line)

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.process.stdin.close()
        try:
            self.process.wait(timeout=4)
        except subprocess.TimeoutExpired:
            self.process.kill()
            self.process.wait(timeout=4)
        self.reader.join(timeout=4)
        self.process.stdout.close()


@contextmanager
def server(bin_dir, *, prepare_tls=None):
    with TemporaryDirectory(prefix='reddington-pg-probe-') as scratch:
        root = Path(scratch)
        user = pwd.getpwuid(os.geteuid()).pw_name
        socket = root / 'socket'
        socket.mkdir()
        data = root / 'data'
        pg_ctl = bin_dir / 'pg_ctl'
        command(bin_dir / 'initdb', '-D', data, '--auth-local=peer', '--auth-host=scram-sha-256',
                '--locale=C', '--encoding=UTF8', '-U', user, '--no-instructions')
        listen = ''
        if prepare_tls is not None:
            prepare_tls(root, data)
            listen = '127.0.0.1'
        options = (
            f"-c listen_addresses='{listen}' -k {socket} -p 55441 "
            "-c fsync=on -c full_page_writes=on -c synchronous_commit=on "
            "-c shared_buffers=16MB -c max_connections=8 -c jit=off"
        )
        connection = [str(bin_dir/'psql'), '-X', '-A', '-t', '-q', '-v', 'ON_ERROR_STOP=1',
                      '-h', str(socket), '-p', '55441', '-U', user, '-d', 'postgres']

        def start():
            command(pg_ctl, '-D', data, '-l', root/'server.log', '-o', options, '-w', '-t', '10', 'start')

        def stop(mode):
            command(pg_ctl, '-D', data, '-m', mode, '-w', '-t', '10', 'stop')

        def restart(while_stopped=None):
            stop('immediate')
            if while_stopped is not None:
                while_stopped()
            start()

        try:
            start()
            yield connection, restart
        finally:
            if (data/'postmaster.pid').exists():
                stop('fast')


def exercise(connection, restart):
    with ExitStack() as stack:
        first = stack.enter_context(Client(connection))
        other = stack.enter_context(Client(connection))
        settings = first.sql("SELECT current_setting('listen_addresses'), current_setting('fsync'), current_setting('synchronous_commit'), current_setting('full_page_writes');")
        assert settings == ['|on|on|on'], settings
        assert first.sql(SCHEMA) == []

        first.sql('BEGIN;')
        assert first.sql(CLAIM.format(worker='worker_a')) == ['1|1']
        other.sql('BEGIN;')
        assert other.sql(CLAIM.format(worker='worker_b')) == ['2|1']
        other.sql('COMMIT;')
        first.sql('COMMIT;')

        first.sql("UPDATE probe_steps SET deadline=clock_timestamp()-interval '1 second' WHERE run_id=1;")
        assert first.sql(COMPLETE.format(worker='worker_a', epoch=1)) == []
        assert other.sql(CLAIM.format(worker='worker_b')) == ['1|2']
        assert first.sql(COMPLETE.format(worker='worker_a', epoch=1)) == []

        assert other.sql("""INSERT INTO probe_runs(workflow,request_key,revision,input_signature)
            VALUES ('synthetic','run-one',2,'{"sample":1.0}') ON CONFLICT(workflow,request_key) DO NOTHING RETURNING id;""") == []
        assert other.sql("""SELECT id,revision,input_signature='{"sample":1.0}',input_signature='{"sample":1}'
            FROM probe_runs WHERE workflow='synthetic' AND request_key='run-one';""") == ['1|2|t|f']

        first.sql('BEGIN;')
        assert first.sql(EVENT.format(run=1, kind='leased')) == ['1']
        assert other.sql('SELECT event_no FROM probe_events WHERE run_id=1 AND event_no>0 ORDER BY event_no;') == []
        other.sql("SET lock_timeout='300ms';")
        try:
            other.sql(EVENT.format(run=1, kind='contending'))
        except RuntimeError as error:
            assert 'lock timeout' in str(error), error
        else:
            raise AssertionError('a second writer allocated a cursor under the same run lock')
        other = stack.enter_context(Client(connection))
        assert other.sql(EVENT.format(run=2, kind='leased')) == ['1']
        first.sql('COMMIT;')
        assert other.sql('SELECT event_no FROM probe_events WHERE run_id=1 AND event_no>0 ORDER BY event_no;') == ['1']

        other.sql('BEGIN;')
        assert other.sql(COMPLETE.format(worker='worker_b', epoch=2)) == ['checkpoint']
        assert other.sql(EVENT.format(run=1, kind='completed')) == ['2']
        other.sql('COMMIT;')
        first.sql('BEGIN;')
        assert first.sql(EVENT.format(run=1, kind='uncommitted')) == ['3']
        restart()
    with Client(connection) as reopened:
        assert reopened.sql('SELECT r.revision,s.result FROM probe_runs r JOIN probe_steps s ON s.run_id=r.id WHERE r.id=1;') == ['2|checkpoint']
        assert reopened.sql('SELECT event_no,kind FROM probe_events WHERE run_id=1 ORDER BY event_no;') == ['1|leased','2|completed']
        assert reopened.sql(EVENT.format(run=1, kind='recovered')) == ['3']
    return {'separate_worker_claims': True, 'expired_and_stale_epochs_rejected': True,
            'idempotent_input_signature': True, 'cursor_per_run': True,
            'same_run_event_writer_lock_verified': True,
            'checkpoint_and_events_recovered_after_immediate_shutdown': True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--bin-dir', type=Path, required=True)
    args = parser.parse_args()
    bin_dir = args.bin_dir.resolve()
    with server(bin_dir) as (connection, restart):
        evidence = exercise(connection, restart)
    version = command(bin_dir / 'postgres', '--version').stdout.strip()
    print(json.dumps({'server': version, 'transport': 'private Unix socket with peer authentication', **evidence}))


if __name__ == '__main__':
    main()
