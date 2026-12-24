"""Exercise the opt-in client against a fixture that listens only on isolated loopback."""

import argparse
import os
from pathlib import Path
import subprocess

from postgres_queue_probe import server


def openssl(root, *arguments):
    subprocess.run(
        ['openssl', *arguments], cwd=root, check=True,
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=10,
    )


def certificates(root):
    for authority in ('ca', 'wrong-ca'):
        openssl(root, 'req', '-new', '-x509', '-newkey', 'ec',
                '-pkeyopt', 'ec_paramgen_curve:P-256', '-noenc', '-days', '2',
                '-subj', f'/CN=Reddington test {authority}',
                '-addext', 'basicConstraints=critical,CA:TRUE',
                '-keyout', f'{authority}.key', '-out', f'{authority}.pem')

    for name, subject, extension, authority in (
        ('server', 'test-db', 'subjectAltName=DNS:db.reddington.test\nextendedKeyUsage=serverAuth', 'ca'),
        ('coordinator', 'rdd_fixture_coordinator', 'extendedKeyUsage=clientAuth', 'ca'),
        ('worker', 'rdd_fixture_worker', 'extendedKeyUsage=clientAuth', 'ca'),
        ('second', 'rdd_fixture_second', 'extendedKeyUsage=clientAuth', 'ca'),
        ('untrusted', 'rdd_fixture_coordinator', 'extendedKeyUsage=clientAuth', 'wrong-ca'),
    ):
        openssl(root, 'req', '-new', '-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:P-256',
                '-noenc', '-subj', f'/CN={subject}', '-keyout', f'{name}.key', '-out', f'{name}.csr')
        (root / 'extensions').write_text(extension + '\n')
        openssl(root, 'x509', '-req', '-in', f'{name}.csr', '-CA', f'{authority}.pem',
                '-CAkey', f'{authority}.key',
                '-CAcreateserial', '-days', '2', '-extfile', 'extensions', '-out', f'{name}.pem')
        (root / f'{name}.key').chmod(0o600)


def prepare(root, data):
    certificates(root)
    with (data / 'postgresql.conf').open('a') as config:
        config.write("\nssl = on\n"
                     "ssl_cert_file = '../server.pem'\n"
                     "ssl_key_file = '../server.key'\n"
                     "ssl_ca_file = '../ca.pem'\n")
    (data / 'pg_hba.conf').write_text(
        'local all all peer\n'
        'hostnossl all all 127.0.0.1/32 reject\n'
        'hostssl postgres rdd_coordinator,rdd_worker 127.0.0.1/32 cert map=tls_fixture\n'
        'host all all 127.0.0.1/32 reject\n'
    )
    (data / 'pg_ident.conf').write_text(
        'tls_fixture rdd_fixture_coordinator rdd_coordinator\n'
        'tls_fixture rdd_fixture_worker rdd_worker\n'
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--bin-dir', required=True, type=Path)
    parser.add_argument('--release', action='store_true', help='Measure the release build')
    args = parser.parse_args()
    interfaces = {line.split(':', 1)[0].strip() for line in Path('/proc/net/dev').read_text().splitlines()[2:]}
    if interfaces != {'lo'}:
        parser.error('start the fixture in a loopback-only network namespace')
    with server(args.bin_dir.resolve(), prepare_tls=prepare) as (connection, _restart):
        parameters = [connection[connection.index(flag) + 1] for flag in ('-h', '-p', '-U', '-d')]
        names = ('SOCKET', 'PORT', 'ROLE', 'DATABASE')
        env = {**os.environ, **{f'REDDINGTON_TEST_PG_{n}': value for n, value in zip(names, parameters)}}
        subprocess.run(connection, check=True, timeout=10,
                       input=Path(__file__).with_name('fixtures').joinpath('postgres_authority.sql').read_text(),
                       text=True)
        command = ['cargo', 'test', '--locked', '--offline', '--features', 'postgres-tls']
        if args.release:
            command.append('--release')
        command += ['--test', 'postgres_pure_admission', '--', '--ignored', '--exact',
                    'postgres_tls::postgres_loopback_tls_contract', '--nocapture']
        subprocess.run(command, env=env, check=True, timeout=300)


if __name__ == '__main__':
    main()
