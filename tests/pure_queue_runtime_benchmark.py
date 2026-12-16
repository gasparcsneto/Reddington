"""Compare the two pure Rust queue ports under the same durable local workload."""

import argparse
from contextlib import contextmanager
from hashlib import sha256
import json
import os
from pathlib import Path
from statistics import median, quantiles
import subprocess
from tempfile import TemporaryDirectory

from postgres_queue_probe import server


@contextmanager
def fixture(backend, bin_dir):
    if backend == 'sqlite':
        with TemporaryDirectory(prefix='reddington-pure-sqlite-') as directory:
            yield {'REDDINGTON_BENCH_SQLITE_DIR': directory}
        return
    with server(bin_dir) as (connection, _):
        settings = subprocess.check_output(
            [*connection, '-F', '|',
             '-c', "SELECT current_setting('fsync'),current_setting('full_page_writes'),"
             "current_setting('synchronous_commit'),current_setting('listen_addresses')"],
            text=True, timeout=10,
        ).strip()
        if settings != 'on|on|on|':
            raise RuntimeError(f'unexpected PostgreSQL durability settings {settings}')
        names = ('SOCKET', 'PORT', 'ROLE', 'DATABASE')
        yield {f'REDDINGTON_TEST_PG_{name}': connection[connection.index(flag)+1]
               for name, flag in zip(names, ('-h', '-p', '-U', '-d'))}


def run(backend, profile, jobs, workers, bin_dir):
    with fixture(backend, bin_dir) as settings:
        env = {**os.environ, **settings, 'REDDINGTON_BENCH_BACKEND': backend,
               'REDDINGTON_BENCH_JOBS': str(jobs), 'REDDINGTON_BENCH_WORKERS': str(workers)}
        args = ['cargo', 'test', '--offline', '--locked', '--features', 'postgres-experimental']
        if profile == 'release':
            args += ['--release']
        args += ['--test', 'postgres_pure_admission', '--',
                 '--ignored', '--exact', 'pure_queue_port_benchmark::pure_queue_port_runtime_benchmark',
                 '--nocapture']
        finished = subprocess.run(args, env=env, text=True, stdout=subprocess.PIPE, timeout=300)
        if finished.returncode:
            raise RuntimeError(f'{backend}/{profile}/{workers} failed\n{finished.stdout}')
        lines = [line.removeprefix('QUEUE_PORT_RESULT ') for line in finished.stdout.splitlines()
                 if line.startswith('QUEUE_PORT_RESULT ')]
        if len(lines) != 1:
            raise RuntimeError('benchmark returned no unique measurement')
        sample = json.loads(lines[0])
        for name in ('admission_seconds', 'submission_to_terminal_seconds'):
            values = sample.pop(name)
            p95 = quantiles(values, n=100, method='inclusive')[94]
            sample[name.replace('_seconds', '_ms')] = {
                'p50': round(1000 * median(values), 3), 'p95': round(1000 * p95, 3),
            }
        return sample


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--bin-dir', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--jobs', type=int, choices=range(2, 129), default=128)
    parser.add_argument('--rounds', type=int, choices=range(1, 4), default=3)
    parser.add_argument('--profile', action='append', choices=('debug', 'release'))
    args = parser.parse_args()
    profiles = args.profile or ('debug', 'release')
    rows = []
    for profile in profiles:
        for workers in (1, 4):
            for sample in range(args.rounds):
                backends = ('sqlite', 'postgres') if sample % 2 == 0 else ('postgres', 'sqlite')
                for backend in backends:
                    result = run(backend, profile, args.jobs, workers, args.bin_dir.resolve())
                    result.update(backend=backend, profile=profile, round=sample + 1)
                    rows.append(result)
                    print(f'{profile} {backend} workers={workers} round={sample + 1} '
                          f'jobs/s={result["jobs_per_second"]:.2f}', flush=True)
    sources = ('tests/durable/pure_queue_port_benchmark.rs', 'tests/pure_queue_runtime_benchmark.py')
    args.output.write_text(json.dumps({
        'baseline': subprocess.check_output(['git', 'rev-parse', 'HEAD'], text=True).strip(),
        'source_sha256': {source: sha256(Path(source).read_bytes()).hexdigest() for source in sources},
        'rustc': subprocess.check_output(['rustc', '--version'], text=True).strip(),
        'postgresql': subprocess.check_output(
            [str(args.bin_dir.resolve() / 'postgres'), '--version'], text=True).strip(),
        'clock_ticks_per_second': os.sysconf('SC_CLK_TCK'),
        'cpu_limit': Path('/sys/fs/cgroup/cpu.max').read_text().strip(),
        'memory_limit_bytes': Path('/sys/fs/cgroup/memory.max').read_text().strip(),
        'jobs_per_round': args.jobs,
        'rounds': args.rounds,
        'measurements': rows,
    }, ensure_ascii=False, indent=2) + '\n')


if __name__ == '__main__':
    main()
