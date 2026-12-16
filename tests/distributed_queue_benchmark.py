"""Compare a synthetic SQL queue with matched transactions and local durable commits."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack, closing, contextmanager
import json
import os
from pathlib import Path
import sqlite3
from statistics import median, quantiles
from tempfile import TemporaryDirectory
from time import perf_counter, process_time, sleep

import psycopg

from postgres_queue_probe import server

PAYLOAD = 'x' * 128
LEASE_MS = 30_000
RECOVERY_LEASE_MS = 250
DDL = (
    '''CREATE TABLE jobs(
        id bigint PRIMARY KEY, payload text NOT NULL, worker int, deadline bigint,
        epoch int NOT NULL DEFAULT 0, output text
    )''',
    '''CREATE TABLE events(
        job bigint NOT NULL REFERENCES jobs(id), number int NOT NULL, kind text NOT NULL,
        PRIMARY KEY(job,number)
    )''',
)
SQLITE_CLOCK = "CAST((julianday('now')-2440587.5)*86400000 AS bigint)"
POSTGRES_CLOCK = 'CAST(extract(epoch from clock_timestamp())*1000 AS bigint)'


class Queue:
    def __init__(self, connection, postgres):
        self.connection = connection
        self.postgres = postgres
        self.clock = POSTGRES_CLOCK if postgres else SQLITE_CLOCK

    def execute(self, sql, *parameters):
        statement = sql.replace('?', '%s') if self.postgres else sql
        return self.connection.execute(statement, parameters)

    @contextmanager
    def write(self):
        if self.postgres:
            with self.connection.transaction():
                yield
            return
        self.connection.execute('BEGIN IMMEDIATE')
        try:
            yield
        except BaseException:
            self.connection.execute('ROLLBACK')
            raise
        else:
            self.connection.execute('COMMIT')

    def event(self, job, number, kind):
        self.execute('INSERT INTO events(job,number,kind) VALUES (?,?,?)', job, number, kind)

    def admit(self, job):
        with self.write():
            self.execute('INSERT INTO jobs(id,payload) VALUES (?,?)', job, PAYLOAD)
            self.event(job, 1, 'admitted')

    def claim(self, worker, lease_ms=LEASE_MS):
        lock = ' FOR UPDATE SKIP LOCKED' if self.postgres else ''
        with self.write():
            ready = self.execute(f'''SELECT id,epoch,payload FROM jobs WHERE output IS NULL
                AND (worker IS NULL OR deadline<={self.clock}) ORDER BY id LIMIT 1{lock}''').fetchone()
            if ready is None:
                return None
            job, previous, payload = ready
            epoch = previous + 1
            self.execute(f'UPDATE jobs SET worker=?,epoch=?,deadline={self.clock}+? WHERE id=?',
                         worker, epoch, lease_ms, job)
            self.event(job, epoch + 1, 'claimed')
            return job, epoch, payload

    def finish(self, worker, claim):
        job, epoch, payload = claim
        with self.write():
            if self.postgres:
                self.execute('SELECT id FROM jobs WHERE id=? FOR UPDATE', job).fetchone()
            result = self.execute(f'''UPDATE jobs SET output=? WHERE id=? AND worker=? AND epoch=?
                AND deadline>{self.clock} AND output IS NULL''', payload, job, worker, epoch)
            if result.rowcount == 0:
                return False
            self.event(job, epoch + 2, 'completed')
            return True


def sqlite_connection(path):
    connection = sqlite3.connect(path, isolation_level=None, check_same_thread=False)
    connection.executescript('PRAGMA busy_timeout=3000; PRAGMA journal_mode=WAL; '
                             'PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON;')
    return connection


def durations(times):
    percentiles = quantiles(times, n=100, method='inclusive')
    return {name: round(value * 1000, 3) for name, value in
            (('p50', median(times)), ('p95', percentiles[94]), ('p99', percentiles[98]))}


def metrics(pid):
    root = Path('/proc') / str(pid)
    rss = next(int(line.split()[1]) for line in (root / 'status').read_text().splitlines()
               if line.startswith('VmRSS:'))
    fields = (root / 'stat').read_text().rsplit(')', 1)[1].split()
    return rss, int(fields[11]) + int(fields[12])


def server_metrics(data_dir, observer):
    if data_dir is None:
        return None
    parent = int((data_dir / 'postmaster.pid').read_text().splitlines()[0])
    children = observer.execute('SELECT pid FROM pg_stat_activity WHERE pid IS NOT NULL').fetchall()
    pids = {parent, *(pid for pid, in children)}
    try:
        return {pid: metrics(pid) for pid in pids}
    except (FileNotFoundError, PermissionError, ProcessLookupError):
        return {}


def server_usage(before, after):
    if before is None:
        return None
    if not before or not after or before.keys() != after.keys():
        return {'comparable_process_set': False}
    ticks = sum(after[pid][1] - before[pid][1] for pid in before)
    return {'comparable_process_set': True, 'cpu_seconds': round(ticks / os.sysconf('SC_CLK_TCK'), 3),
            'summed_process_rss_kib_after': sum(value[0] for value in after.values()),
            'process_count': len(after)}


def wait_for_claim(queue, worker):
    deadline = perf_counter() + 3
    misses = 0
    while perf_counter() < deadline:
        result = queue.claim(worker)
        if result is not None:
            return result, misses
        misses += 1
        sleep(0.001)
    raise TimeoutError('ready queue did not make progress in the fixture')


def recovery(connect, postgres, job):
    with closing(connect()) as connection:
        departed = Queue(connection, postgres)
        departed.admit(job)
        old_claim = departed.claim(0, RECOVERY_LEASE_MS)
        assert old_claim == (job, 1, PAYLOAD)
        abandoned = perf_counter()
    with closing(connect()) as connection:
        successor = Queue(connection, postgres)
        start = perf_counter()
        new_claim, misses = wait_for_claim(successor, 1)
        claimed = perf_counter()
        assert new_claim == (job, 2, PAYLOAD)
        assert not successor.finish(0, old_claim)
        assert successor.finish(1, new_claim)
        items = successor.execute('SELECT kind FROM events WHERE job=? ORDER BY number', job).fetchall()
        assert tuple(row[0] for row in items) == ('admitted', 'claimed', 'claimed', 'completed')
    return {'lease_ms': RECOVERY_LEASE_MS, 'abandon_to_claim_ms': round((claimed-abandoned)*1000, 3),
            'reopen_poll_to_claim_ms': round((claimed-start)*1000, 3), 'empty_claim_attempts': misses,
            'stale_finish_refused': True, 'completed_once': True}


def measure(connect, postgres, jobs, workers, data_dir=None):
    with ExitStack() as stack:
        observer = Queue(stack.enter_context(closing(connect())), postgres)
        for statement in DDL:
            observer.execute(statement)
        queues = [Queue(stack.enter_context(closing(connect())), postgres) for _ in range(workers)]
        if postgres:
            settings = tuple(observer.execute("SELECT current_setting('fsync'), current_setting('synchronous_commit'), current_setting('full_page_writes'), current_setting('listen_addresses')").fetchone())
            assert settings == ('on', 'on', 'on', '')
        else:
            assert observer.execute('PRAGMA journal_mode').fetchone()[0] == 'wal'
            assert observer.execute('PRAGMA synchronous').fetchone()[0] == 2
        pool = stack.enter_context(ThreadPoolExecutor(max_workers=workers))
        work = [range(index, jobs, workers) for index in range(workers)]

        def admit_batch(index):
            times = []
            for job in work[index]:
                start = perf_counter()
                queues[index].admit(job)
                times.append(perf_counter() - start)
            return times

        def complete_batch(index):
            completed = []
            for _ in work[index]:
                start = perf_counter()
                claim, misses = wait_for_claim(queues[index], index)
                assert queues[index].finish(index, claim)
                completed.append((claim[0], perf_counter()-start, misses))
            return completed

        before = server_metrics(data_dir, observer)
        cpu_start = process_time()
        start = perf_counter()
        admit_times = [sample for group in pool.map(admit_batch, range(workers)) for sample in group]
        admitted = perf_counter()
        completed = [item for group in pool.map(complete_batch, range(workers)) for item in group]
        end = perf_counter()
        client_cpu = process_time() - cpu_start
        after = server_metrics(data_dir, observer)
        assert len({job for job, _, _ in completed}) == jobs
        assert observer.execute('SELECT count(*) FROM jobs WHERE output=payload AND epoch=1').fetchone()[0] == jobs
        assert observer.execute('SELECT count(*) FROM events').fetchone()[0] == jobs * 3
        connection_counts = workers + 1
    return {'backend': 'postgresql' if postgres else 'sqlite', 'workers': workers, 'jobs': jobs,
            'connections_during_measurement': connection_counts,
            'unique_completed_jobs': len(completed), 'committed_events': jobs * 3,
            'admission_latency_ms': durations(admit_times),
            'claim_to_completion_client_latency_ms': durations([seconds for _, seconds, _ in completed]),
            'completion_jobs_per_second': round(jobs/(end-admitted), 3),
            'admission_and_execution_jobs_per_second': round(jobs/(end-start), 3),
            'empty_claim_attempts': sum(misses for _, _, misses in completed),
            'client_cpu_seconds': round(client_cpu, 4), 'client_rss_kib_after': metrics(os.getpid())[0],
            'separate_server_usage': server_usage(before, after),
            'recovery_after_worker_disconnect': recovery(connect, postgres, jobs)}


def postgres_case(bin_dir, jobs, workers):
    with server(bin_dir) as (arguments, _):
        host, port, user, database = (arguments[arguments.index(flag)+1] for flag in ('-h', '-p', '-U', '-d'))

        def connect():
            return psycopg.connect(host=host, port=port, user=user, dbname=database, autocommit=True,
                                   connect_timeout=3, options='-c statement_timeout=5000')

        return measure(connect, True, jobs, workers, Path(host).parent / 'data')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--bin-dir', type=Path, required=True)
    parser.add_argument('--jobs', type=int, default=128, choices=(8, 32, 128))
    parser.add_argument('--rounds', type=int, default=3, choices=(1, 3))
    args = parser.parse_args()
    samples = []
    for round_number in range(1, args.rounds + 1):
        modes = ('sqlite', 'postgresql') if round_number % 2 else ('postgresql', 'sqlite')
        for workers in (1, 4):
            for backend in modes:
                if backend == 'postgresql':
                    result = postgres_case(args.bin_dir.resolve(), args.jobs, workers)
                else:
                    with TemporaryDirectory(prefix='reddington-sqlite-queue-') as temporary:
                        database = Path(temporary) / 'work.sqlite'
                        result = measure(lambda: sqlite_connection(database), False, args.jobs, workers)
                samples.append({'round': round_number, **result})
    print(json.dumps({'fixture_payload_bytes': len(PAYLOAD), 'sqlite_version': sqlite3.sqlite_version,
                      'psycopg_version': psycopg.__version__, 'libpq_version': psycopg.pq.version(),
                      'samples': samples}, indent=2))


if __name__ == '__main__':
    main()
