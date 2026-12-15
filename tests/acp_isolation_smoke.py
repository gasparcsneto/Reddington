"""Test the production ACP sandbox against a host listener and private fixture."""
from pathlib import Path
import socket
import subprocess
import sys
from tempfile import TemporaryDirectory

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from integrations.acp import PEER_HOME, sandbox_command


def main():
    with TemporaryDirectory(prefix="reddington-acp-isolation-") as root, socket.socket() as listener:
        directory = Path(root)
        profile = directory / "profile"
        profile.mkdir()
        fixture = directory / "readonly"
        fixture.write_text("operator input")
        private = directory / "private"
        private.write_text("host only")
        listener.bind(("127.0.0.1", 0))
        listener.listen()
        command = ["/usr/bin/python3", "-c", """
import errno
from pathlib import Path
import os
import socket
import sys

assert Path(sys.argv[1]).read_text() == 'operator input'
try:
    Path(sys.argv[1]).write_text('unexpected write')
except OSError as error:
    assert error.errno in (errno.EROFS, errno.EACCES)
else:
    raise AssertionError('read-only mount accepted a write')
assert not Path(sys.argv[2]).exists()
assert os.environ.get('REDDINGTON_TEST_SECRET') is None
try:
    socket.create_connection(('127.0.0.1', int(sys.argv[3])), timeout=.5)
except OSError:
    pass
else:
    raise AssertionError('peer accessed the host listener')
Path(sys.argv[4], 'peer-write').write_text('session state')
""", str(fixture), str(private), str(listener.getsockname()[1]), PEER_HOME]
        subprocess.run(sandbox_command(command, profile, [fixture]), check=True, timeout=5,
                       env={"REDDINGTON_TEST_SECRET": "fixture-only"})
        assert (profile / "peer-write").read_text() == "session state"
    print("ACP isolation passed: read-only input, private profile, cleared environment and isolated host network.")


if __name__ == "__main__":
    main()
