"""Exercise the capsule relay's fixed socket and half-close behavior."""

from pathlib import Path
import socket
from tempfile import TemporaryDirectory
from threading import Thread
from time import monotonic
import unittest

from integrations.acp_relay import loopback_relay


class AcpRelayTests(unittest.TestCase):
    def test_loopback_forwards_only_to_bound_unix_socket_and_preserves_half_close(self):
        with TemporaryDirectory(prefix="reddington-acp-relay-") as directory:
            front = Path(directory) / "broker.sock"
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as broker:
                broker.settimeout(3)
                broker.bind(str(front))
                broker.listen(1)
                observed = []

                def run_backend():
                    with broker.accept()[0] as conn:
                        conn.settimeout(3)
                        with conn.makefile("rb") as request:
                            observed.append(request.read())
                        conn.sendall(b"fixed-broker-reply")

                process = Thread(target=run_backend, daemon=True)
                process.start()
                try:
                    with loopback_relay(front, monotonic() + 3) as port:
                        with socket.create_connection(("127.0.0.1", port), timeout=3) as client:
                            client.sendall(b"fixed-request")
                            client.shutdown(socket.SHUT_WR)
                            with client.makefile("rb") as response:
                                self.assertEqual(response.read(), b"fixed-broker-reply")
                finally:
                    process.join(4)
                self.assertFalse(process.is_alive())
                self.assertEqual(observed, [b"fixed-request"])


if __name__ == "__main__":
    unittest.main()
