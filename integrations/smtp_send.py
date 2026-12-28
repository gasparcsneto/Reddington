"""Hands one plain-text message to an SMTP server.

The server and the account come from the environment variable the request
names: `smtps://user:password@host[:465]` (TLS from the first byte) or
`smtp://user:password@host[:587]` (STARTTLS, required). A relay that takes
plain connections is named with `?tls=none`; nothing else turns TLS off.

The answer on stdout is one JSON object: `{"ok_helper": true, "status": 250}`
or `{"ok_helper": true, "error": "<kind>"}`. It never holds the URL, the
account or what the server said.
"""
import datetime
import json
import os
import smtplib
import ssl
import sys
from email import policy
from email.message import EmailMessage
from email.utils import format_datetime, make_msgid
from urllib.parse import parse_qsl, unquote, urlsplit


class Refused(Exception):
    def __init__(self, kind, code=None):
        super().__init__(kind)
        self.kind = kind
        self.code = code


def server_of(raw):
    """Host, port, account and whether TLS is used, from the variable's value."""
    try:
        url = urlsplit(raw.strip())
        port = url.port
        options = parse_qsl(url.query, keep_blank_values=True, strict_parsing=True) if url.query else []
    except ValueError:
        raise Refused("bad_url") from None
    if url.scheme not in ("smtp", "smtps") or not url.hostname or url.path not in ("", "/") or url.fragment:
        raise Refused("bad_url")
    plain = False
    for name, value in options:
        if (name, value) != ("tls", "none") or url.scheme != "smtp" or plain:
            raise Refused("bad_url")
        plain = True
    user = None if url.username is None else unquote(url.username)
    password = unquote(url.password or "")
    if user == "":
        raise Refused("bad_url")
    return {
        "host": url.hostname,
        "port": port or (465 if url.scheme == "smtps" else 587),
        "user": user,
        "password": password,
        "mode": "tls" if url.scheme == "smtps" else ("plain" if plain else "starttls"),
    }


def message_of(request):
    try:
        message = EmailMessage(policy=policy.SMTP)
        message["From"] = request["from"]
        message["To"] = ", ".join(request["to"])
        message["Subject"] = request["subject"]
        message["Date"] = format_datetime(datetime.datetime.now(datetime.timezone.utc))
        message["Message-ID"] = make_msgid(domain=request["from"].rsplit("@", 1)[1])
        # Mail a program wrote: an out-of-office answer should not come back.
        message["Auto-Submitted"] = "auto-generated"
        message.set_content(request["text"])
        return message.as_bytes()
    except (ValueError, IndexError, UnicodeError):
        raise Refused("bad_message") from None


def expect(reply, wanted, kind):
    if reply[0] not in wanted:
        raise Refused(kind, reply[0])


def send(request):
    server = server_of(os.environ.get(request["url_env"], ""))
    body = message_of(request)
    seconds = max(1.0, request["timeout_ms"] / 1000)
    context = ssl.create_default_context()
    try:
        if server["mode"] == "tls":
            link = smtplib.SMTP_SSL(server["host"], server["port"], local_hostname="localhost",
                                    timeout=seconds, context=context)
        else:
            link = smtplib.SMTP(server["host"], server["port"], local_hostname="localhost", timeout=seconds)
    except ssl.SSLError:
        raise Refused("tls_failed") from None
    except TimeoutError:
        raise Refused("timeout") from None
    except (OSError, smtplib.SMTPException):
        raise Refused("connect_failed") from None
    try:
        expect(link.ehlo(), (250,), "rejected")
        if server["mode"] == "starttls":
            # Before the account or the message: a server without it gets neither.
            if not link.has_extn("starttls"):
                raise Refused("tls_unavailable")
            expect(link.starttls(context=context), (220,), "tls_unavailable")
            expect(link.ehlo(), (250,), "rejected")
        if server["user"] is not None:
            if not link.has_extn("auth"):
                raise Refused("auth_unavailable")
            link.login(server["user"], server["password"])
        expect(link.mail(request["from"]), (250,), "sender_refused")
        for address in request["to"]:
            # One refused address and nobody gets the message: no half-delivered mail.
            expect(link.rcpt(address), (250, 251), "recipient_refused")
        expect(link.data(body), (250,), "rejected")
    except smtplib.SMTPAuthenticationError as error:
        raise Refused("auth_failed", error.smtp_code) from None
    except smtplib.SMTPNotSupportedError:
        raise Refused("auth_unavailable") from None
    except ssl.SSLError:
        raise Refused("tls_failed") from None
    except TimeoutError:
        raise Refused("timeout") from None
    except (smtplib.SMTPException, OSError):
        raise Refused("rejected") from None
    finally:
        try:
            link.quit()
        except (smtplib.SMTPException, OSError):
            pass
    return 250


def main():
    try:
        answer = {"ok_helper": True, "status": send(json.load(sys.stdin))}
    except Refused as refused:
        answer = {"ok_helper": True, "error": refused.kind}
        if isinstance(refused.code, int) and 200 <= refused.code <= 599:
            answer["smtp_code"] = refused.code
    except (KeyError, TypeError, ValueError):
        answer = {"ok_helper": True, "error": "bad_request"}
    json.dump(answer, sys.stdout)


if __name__ == "__main__":
    main()
