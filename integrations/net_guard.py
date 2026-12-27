"""What the outbound helpers share: which addresses a workflow may not reach,
a connection that goes to the address that was checked, and redirects that
never carry a credential to another site."""

import http.client
import ipaddress
import socket
import urllib.error
import urllib.request
from urllib.parse import urlparse

BLOCKED = "private, loopback, or link-local hosts are blocked"
NAT64 = ipaddress.ip_network("64:ff9b::/96")
# Carrier-grade NAT. Not "private" to the standard library, but the address
# of the metadata service on some clouds and of every tailnet.
SHARED = ipaddress.ip_network("100.64.0.0/10")


def private_address(address):
    """True for an address that is not a public unicast address, also when it
    is an IPv4 address written inside an IPv6 one."""
    if address.version == 6:
        inner = address.ipv4_mapped or address.sixtofour
        if inner is None and address.teredo:
            inner = address.teredo[1]
        if inner is None and address in NAT64:
            inner = ipaddress.ip_address(int(address) & 0xFFFFFFFF)
        if inner is not None:
            return private_address(inner)
    return (
        not address.is_global
        or address.is_multicast
        or address.is_reserved
        or (address.version == 4 and address in SHARED)
    )


def literal(host):
    try:
        return ipaddress.ip_address((host or "").strip("[]").split("%", 1)[0])
    except ValueError:
        return None


def private_host(host):
    """A first answer for a clear error message. The check that counts is made
    on the address the connection is opened to (`guarded_opener`)."""
    lowered = (host or "").lower().strip("[]").rstrip(".")
    if lowered in {"localhost", "0.0.0.0"} or lowered.endswith(".localhost"):
        return True
    address = literal(lowered)
    if address is not None:
        return private_address(address)
    try:
        infos = socket.getaddrinfo(host, None)
    except OSError:
        return False
    return any(
        private_address(found)
        for found in (literal(info[4][0]) for info in infos)
        if found is not None
    )


def connect_checked(address, timeout=socket._GLOBAL_DEFAULT_TIMEOUT, source_address=None):
    """Resolves once, refuses if any answer is a private address, and connects
    to an address of that answer: a name cannot answer one thing to the check
    and another to the connection."""
    host, port = address
    infos = socket.getaddrinfo(host, port, type=socket.SOCK_STREAM)
    for info in infos:
        found = literal(info[4][0])
        if found is None or private_address(found):
            raise urllib.error.URLError(BLOCKED)
    last = None
    for family, kind, proto, _, sockaddr in infos:
        sock = None
        try:
            sock = socket.socket(family, kind, proto)
            if timeout is not socket._GLOBAL_DEFAULT_TIMEOUT:
                sock.settimeout(timeout)
            if source_address:
                sock.bind(source_address)
            sock.connect(sockaddr)
            return sock
        except OSError as error:
            last = error
            if sock is not None:
                sock.close()
    raise last or OSError("no address to connect to")


class _CheckedHTTP(http.client.HTTPConnection):
    def __init__(self, *args, **kwargs):
        super().__init__(*args, **kwargs)
        self._create_connection = connect_checked


class _CheckedHTTPS(http.client.HTTPSConnection):
    def __init__(self, *args, **kwargs):
        super().__init__(*args, **kwargs)
        self._create_connection = connect_checked


def _through_proxy(request):
    # A proxy resolves the name itself: its own address is not the target's.
    return request.has_proxy() or bool(getattr(request, "_tunnel_host", None))


class _CheckedHTTPHandler(urllib.request.HTTPHandler):
    def http_open(self, req):
        if _through_proxy(req):
            return super().http_open(req)
        return self.do_open(_CheckedHTTP, req)


class _CheckedHTTPSHandler(urllib.request.HTTPSHandler):
    def https_open(self, req):
        if _through_proxy(req):
            return super().https_open(req)
        return self.do_open(_CheckedHTTPS, req)


def guarded_opener(*handlers, allow_private=False):
    """An opener for addresses a workflow names. Unless private hosts are
    allowed, each connection is checked at the moment it is made."""
    if allow_private:
        return urllib.request.build_opener(*handlers)
    return urllib.request.build_opener(_CheckedHTTPHandler, _CheckedHTTPSHandler, *handlers)


def origin(url):
    parsed = urlparse(url)
    port = parsed.port or {"http": 80, "https": 443}.get(parsed.scheme)
    return parsed.scheme, (parsed.hostname or "").lower(), port


class NoRedirect(urllib.request.HTTPRedirectHandler):
    """For a request that carries a key to one fixed address: a redirect is an
    error to report, never a second place to send the key."""

    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


def send_fixed(request, timeout):
    """Sends a request that carries a key, to the address it names and no further."""
    return urllib.request.build_opener(NoRedirect).open(request, timeout=timeout)
