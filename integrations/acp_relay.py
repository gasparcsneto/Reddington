"""Bridge the Hermes capsule's loopback listener to one fixed broker socket."""

from contextlib import contextmanager, suppress
from pathlib import Path
from selectors import DefaultSelector, EVENT_READ
import socket
from socketserver import BaseRequestHandler, TCPServer
from threading import Thread
from time import monotonic


def budget(deadline):
    left = deadline - monotonic()
    if left <= 0:
        raise TimeoutError("ACP relay deadline")
    return left


def forward(client, peer, deadline):
    with DefaultSelector() as selector:
        selector.register(client, EVENT_READ, peer)
        selector.register(peer, EVENT_READ, client)
        while selector.get_map():
            for key, _ in selector.select(budget(deadline)):
                source, destination = key.fileobj, key.data
                source.settimeout(budget(deadline))
                data = source.recv(4096)
                if data:
                    destination.settimeout(budget(deadline))
                    destination.sendall(data)
                else:
                    selector.unregister(source)
                    with suppress(OSError):
                        destination.shutdown(socket.SHUT_WR)


@contextmanager
def loopback_relay(broker, deadline):
    """Use inside the private network namespace, with only the front socket mounted."""
    if not Path(broker).is_absolute():
        raise ValueError("ACP relay requires an absolute broker socket")

    class Handler(BaseRequestHandler):
        def handle(self):
            with suppress(OSError), socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as connection:
                connection.settimeout(budget(deadline))
                connection.connect(str(broker))
                forward(self.request, connection, deadline)

    with TCPServer(("127.0.0.1", 0), Handler) as server:
        thread = Thread(target=server.serve_forever, kwargs={"poll_interval": .05}, daemon=True)
        thread.start()
        try:
            yield server.server_address[1]
        finally:
            server.shutdown()
            thread.join()
