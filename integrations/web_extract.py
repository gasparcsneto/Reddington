"""Fetch and extract readable content for workflow `web_extract` nodes.

The helper reads a JSON request from stdin and writes a JSON result to stdout.
It uses only the Python standard library (`html.parser`, `urllib`). Secrets are
never accepted in the request and never written to stdout or stderr.
"""

from html.parser import HTMLParser
from html import unescape
import ipaddress
import json
import os
import socket
import sys
import time
import urllib.error
import urllib.request
from urllib.parse import urljoin, urlparse

MAX_REQUEST = 262_144
MAX_HTML = 524_288
MAX_LINKS = 40
MAX_HEADINGS = 40
SKIP_TAGS = {"script", "style", "noscript", "svg", "nav", "footer"}
BLOCK_TAGS = {"p", "div", "section", "article", "main", "header", "tr", "table", "blockquote", "pre"}
HEADING_TAGS = {"h1", "h2", "h3", "h4", "h5", "h6"}
VOID_TAGS = {
    "area", "base", "br", "col", "embed", "hr", "img", "input",
    "link", "meta", "param", "source", "track", "wbr",
}


def fail(message):
    json.dump({"ok_helper": False, "ok": False, "error": message}, sys.stdout)
    sys.stdout.write("\n")
    return 1


def allow_local():
    return os.environ.get("REDDINGTON_ALLOW_LOCAL_WEB_EXTRACT", "").strip() in {"1", "true", "yes"}


def private_host(host):
    lowered = (host or "").lower().strip("[]")
    if lowered in {"localhost", "127.0.0.1", "::1", "0.0.0.0"}:
        return True
    try:
        address = ipaddress.ip_address(lowered)
        return _private_address(address)
    except ValueError:
        pass
    try:
        infos = socket.getaddrinfo(host, None)
    except OSError:
        return False
    for info in infos:
        ip = info[4][0]
        try:
            address = ipaddress.ip_address(ip)
        except ValueError:
            continue
        if _private_address(address):
            return True
    return False


def _private_address(address):
    return (
        address.is_loopback
        or address.is_private
        or address.is_link_local
        or address.is_unspecified
        or address.is_multicast
        or address.is_reserved
    )


def enforce_url(url):
    parsed = urlparse(url)
    if parsed.scheme not in {"http", "https"}:
        raise ValueError("web_extract url must use http or https")
    if parsed.username or parsed.password:
        raise ValueError("web_extract url must not include credentials")
    host = parsed.hostname or ""
    if not host:
        raise ValueError("web_extract url is missing a host")
    if not allow_local() and private_host(host):
        raise ValueError("private, loopback, or link-local hosts are blocked")
    return url


class _NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


def credential_headers(spec):
    headers = {}
    if not spec:
        return headers
    if not isinstance(spec, dict):
        raise ValueError("invalid credential profile")
    kind = str(spec.get("kind") or "")
    header_name = str(spec.get("header_name") or "Authorization")
    prefix = str(spec.get("prefix") or "")
    env_name = spec.get("env_var_name")
    secondary = spec.get("secondary_env_var_name")
    if not isinstance(env_name, str) or env_name not in os.environ or not os.environ[env_name]:
        raise ValueError("referenced credential environment variable is not configured")
    if kind == "basic_auth":
        if not isinstance(secondary, str) or secondary not in os.environ or not os.environ[secondary]:
            raise ValueError("referenced credential environment variable is not configured")
        import base64
        token = base64.b64encode(
            f"{os.environ[env_name]}:{os.environ[secondary]}".encode("utf-8")
        ).decode("ascii")
        headers[header_name] = f"{prefix}{token}" if prefix else f"Basic {token}"
        return headers
    headers[header_name] = f"{prefix}{os.environ[env_name]}"
    return headers


def fetch_html(url, timeout_s, extra_headers=None):
    current = enforce_url(url)
    opener = urllib.request.build_opener(_NoRedirect)
    for _ in range(4):
        headers = {"User-Agent": "ReddingtonWebExtract/0.1", "Accept": "text/html,application/xhtml+xml"}
        if extra_headers:
            headers.update(extra_headers)
        request = urllib.request.Request(
            current,
            headers=headers,
            method="GET",
        )
        try:
            with opener.open(request, timeout=timeout_s) as response:
                raw = response.read(MAX_HTML + 1)
                if len(raw) > MAX_HTML:
                    raw = raw[:MAX_HTML]
                charset = response.headers.get_content_charset() or "utf-8"
                final_url = response.geturl() or current
                enforce_url(final_url)
                return raw.decode(charset, errors="replace"), final_url
        except urllib.error.HTTPError as error:
            if error.code in {301, 302, 303, 307, 308}:
                location = error.headers.get("Location")
                if not location:
                    raise ValueError("redirect missing Location") from error
                current = enforce_url(urljoin(current, location))
                continue
            raise ValueError(f"web_extract fetch returned status {error.code}") from error
    raise ValueError("web_extract exceeded redirect limit")


def _classes(attrs):
    for key, value in attrs:
        if key == "class" and value:
            return value.split()
    return []


def _attr(attrs, name):
    for key, value in attrs:
        if key == name:
            return value or ""
    return ""


def selector_matches(tag, attrs, selector):
    if not selector:
        return True
    token = selector.strip()
    if not token:
        return True
    if token.startswith("#"):
        return _attr(attrs, "id") == token[1:]
    if token.startswith("."):
        return token[1:] in _classes(attrs)
    return tag == token.lower()


class Extractor(HTMLParser):
    def __init__(self, base_url, selector):
        super().__init__(convert_charrefs=True)
        self.base_url = base_url or ""
        self.selector = (selector or "").strip()
        self.title_parts = []
        self.in_title = False
        self.description = ""
        self.og_title = ""
        self.og_description = ""
        self.canonical = ""
        self.skip_depth = 0
        self.focus_depth = 0
        self.focused = not bool(self.selector)
        self.stack = []
        self.markdown = []
        self.text = []
        self.headings = []
        self.links = []
        self._link_href = None
        self._link_text = []
        self._in_pre = 0
        self._heading = None
        self._heading_text = []
        self._list_depth = 0

    def handle_starttag(self, tag, attrs):
        tag = tag.lower()
        if tag == "title":
            self.in_title = True
        if tag == "meta":
            name = (_attr(attrs, "name") or _attr(attrs, "property")).lower()
            content = _attr(attrs, "content").strip()
            if name == "description" and content and not self.description:
                self.description = content
            elif name == "og:title" and content:
                self.og_title = content
            elif name == "og:description" and content:
                self.og_description = content
        if tag == "link" and "canonical" in (_attr(attrs, "rel") or "").lower().split():
            href = _attr(attrs, "href").strip()
            if href:
                self.canonical = urljoin(self.base_url, href) if self.base_url else href
        if tag in VOID_TAGS:
            if tag == "br" and self._active():
                self._emit("\n")
            return
        self.stack.append(tag)
        if tag in SKIP_TAGS:
            self.skip_depth += 1
            return
        if self.selector and selector_matches(tag, attrs, self.selector):
            self.focus_depth += 1
            self.focused = True
        if not self._active():
            return
        if tag in HEADING_TAGS:
            self._heading = tag
            self._heading_text = []
            level = int(tag[1])
            self._emit("\n" + ("#" * level) + " ")
        elif tag == "p":
            self._emit("\n\n")
        elif tag in {"ul", "ol"}:
            self._list_depth += 1
            self._emit("\n")
        elif tag == "li":
            self._emit("\n- ")
        elif tag == "pre":
            self._in_pre += 1
            self._emit("\n```\n")
        elif tag == "code" and not self._in_pre:
            self._emit("`")
        elif tag == "a":
            href = _attr(attrs, "href").strip()
            resolved = urljoin(self.base_url, href) if href and self.base_url else href
            self._link_href = resolved
            self._link_text = []
            if resolved:
                self._emit("[")
        elif tag in BLOCK_TAGS:
            self._emit("\n")

    def handle_endtag(self, tag):
        tag = tag.lower()
        if tag == "title":
            self.in_title = False
        if tag in VOID_TAGS:
            return
        if self.stack:
            self.stack.pop()
        if tag in SKIP_TAGS:
            self.skip_depth = max(0, self.skip_depth - 1)
            return
        active = self._active()
        if self.selector and self.focus_depth and tag:
            # Closing a focused root ends the focused region after this tag.
            pass
        if active:
            if tag in HEADING_TAGS:
                heading = "".join(self._heading_text).strip()
                if heading and len(self.headings) < MAX_HEADINGS:
                    self.headings.append(heading)
                self._heading = None
                self._heading_text = []
                self._emit("\n")
            elif tag == "a":
                label = "".join(self._link_text).strip()
                href = self._link_href or ""
                if href:
                    self._emit(f"]({href})")
                    if len(self.links) < MAX_LINKS:
                        self.links.append({"text": label or href, "href": href})
                self._link_href = None
                self._link_text = []
            elif tag == "pre":
                self._in_pre = max(0, self._in_pre - 1)
                self._emit("\n```\n")
            elif tag == "code" and not self._in_pre:
                self._emit("`")
            elif tag in {"ul", "ol"}:
                self._list_depth = max(0, self._list_depth - 1)
                self._emit("\n")
            elif tag in BLOCK_TAGS or tag == "li":
                self._emit("\n")
        if self.selector and self.focus_depth:
            # Approximate: decrement when leaving a matching open is hard without attrs.
            # Track focus with a parallel stack of booleans.
            pass
        self._leave_focus(tag)

    def handle_startendtag(self, tag, attrs):
        self.handle_starttag(tag, attrs)
        if tag.lower() not in VOID_TAGS:
            self.handle_endtag(tag)

    def handle_data(self, data):
        if self.in_title:
            self.title_parts.append(data)
        if not self._active() or not data:
            return
        if self._in_pre:
            text = data
        else:
            collapsed = " ".join(data.split())
            if not collapsed:
                if data.isspace():
                    self._emit(" ")
                return
            lead = " " if data[:1].isspace() else ""
            trail = " " if data[-1:].isspace() else ""
            text = f"{lead}{collapsed}{trail}"
        if not text:
            return
        if self._heading is not None:
            self._heading_text.append(text.strip())
        if self._link_href is not None:
            self._link_text.append(text.strip())
        self._emit(text)

    def _active(self):
        return self.skip_depth == 0 and self.focused

    def _emit(self, value):
        self.markdown.append(value)
        plain = value.replace("#", "").replace("`", "").replace("[", "").replace("]", "")
        self.text.append(plain)

    def _leave_focus(self, tag):
        if not self.selector:
            return
        # Focus tracking is handled in a dedicated stack below.
        return


class FocusExtractor(Extractor):
    def __init__(self, base_url, selector):
        super().__init__(base_url, selector)
        self.focus_stack = []

    def handle_starttag(self, tag, attrs):
        tag_l = tag.lower()
        matched = bool(self.selector) and selector_matches(tag_l, attrs, self.selector)
        if tag_l not in VOID_TAGS:
            self.focus_stack.append(matched)
            if matched:
                self.focus_depth += 1
        if self.selector:
            self.focused = self.focus_depth > 0 or matched
        selector = self.selector
        self.selector = ""
        super().handle_starttag(tag, attrs)
        self.selector = selector
        if tag_l in VOID_TAGS and self.selector:
            self.focused = self.focus_depth > 0

    def handle_endtag(self, tag):
        tag_l = tag.lower()
        selector = self.selector
        self.selector = ""
        super().handle_endtag(tag)
        self.selector = selector
        if tag_l in VOID_TAGS:
            return
        matched = self.focus_stack.pop() if self.focus_stack else False
        if matched:
            self.focus_depth = max(0, self.focus_depth - 1)
        if selector:
            self.focused = self.focus_depth > 0


def collapse(chunks):
    text = unescape("".join(chunks))
    lines = [line.rstrip() for line in text.splitlines()]
    cleaned = []
    blank = False
    for line in lines:
        if line.strip():
            cleaned.append(line.strip() if not line.startswith("```") else line)
            blank = False
        elif not blank:
            cleaned.append("")
            blank = True
    return "\n".join(cleaned).strip()


def extract(html, base_url, selector, max_chars, mode):
    parser = FocusExtractor(base_url, selector)
    parser.feed(html or "")
    parser.close()
    title = collapse(parser.title_parts) or parser.og_title
    description = parser.description or parser.og_description
    markdown = collapse(parser.markdown)[:max_chars]
    text = collapse(parser.text)[:max_chars]
    links = parser.links[:MAX_LINKS]
    headings = parser.headings[:MAX_HEADINGS]
    if mode == "text":
        markdown = text
    elif mode == "links":
        markdown = "\n".join(f"- [{item['text']}]({item['href']})" for item in links)[:max_chars]
        text = "\n".join(item["href"] for item in links)[:max_chars]
    elif mode == "metadata":
        markdown = "\n".join(
            part for part in [title, description, parser.canonical or base_url] if part
        )[:max_chars]
        text = markdown
    return {
        "title": title,
        "description": description,
        "canonical": parser.canonical or base_url,
        "markdown": markdown,
        "text": text,
        "headings": headings,
        "links": links,
        "link_count": len(links),
        "char_count": len(markdown),
    }


def main():
    raw = sys.stdin.buffer.read(MAX_REQUEST + 1)
    if len(raw) > MAX_REQUEST:
        return fail("request too large")
    try:
        request = json.loads(raw.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError):
        return fail("invalid JSON request")
    if not isinstance(request, dict):
        return fail("request must be an object")
    mode = str(request.get("mode") or "markdown")
    if mode not in {"markdown", "text", "links", "metadata"}:
        return fail("invalid mode")
    try:
        max_chars = int(request.get("max_chars") or 12000)
        timeout_s = int(request.get("timeout_s") or 12)
    except (TypeError, ValueError):
        return fail("max_chars and timeout_s must be integers")
    max_chars = max(1, min(max_chars, 48000))
    timeout_s = max(1, min(timeout_s, 30))
    selector = str(request.get("selector") or "")
    html_input = request.get("html_input")
    url = str(request.get("url") or "").strip()
    started = time.time()
    try:
        extra_headers = credential_headers(request.get("credential_auth"))
        if isinstance(html_input, str) and html_input.strip():
            html = html_input
            final_url = url or "inline:html"
        elif url:
            html, final_url = fetch_html(url, timeout_s, extra_headers)
        else:
            return fail("web_extract requires url or html_input")
        extracted = extract(html, final_url if final_url.startswith("http") else url, selector, max_chars, mode)
    except Exception as error:  # noqa: BLE001 — helper must return a bounded error string
        return fail(str(error)[:240])
    extracted.update({
        "ok_helper": True,
        "ok": True,
        "url": final_url,
        "mode": mode,
        "duration_ms": int((time.time() - started) * 1000),
    })
    json.dump(extracted, sys.stdout)
    sys.stdout.write("\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
