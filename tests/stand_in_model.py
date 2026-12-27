"""A local OpenAI-compatible endpoint for smokes that need a model to answer.

It answers every chat completion with one fixed reply, streamed or whole, and
keeps nothing it is sent.
"""
import json
import threading
import time
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

REPLY = "Stand-in model reply for the smoke."


class Model(BaseHTTPRequestHandler):
    delay = 0.0

    def log_message(self, format, *args):
        return

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers.get("Content-Length", "0"))) or b"{}")
        time.sleep(self.delay)
        if not request.get("stream"):
            body = json.dumps({"choices": [{"message": {"content": REPLY}, "finish_reason": "stop"}]}).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        for word in REPLY.split(" "):
            frame = json.dumps({"choices": [{"delta": {"content": word + " "}}]})
            self.wfile.write(f"data: {frame}\n\n".encode())
            self.wfile.flush()
        self.wfile.write(b"data: [DONE]\n\n")
        self.wfile.flush()


@contextmanager
def serving(delay=0.0):
    """Yields the base URL to register as an `openai_compatible` provider. `delay` is how long each answer takes."""
    server = ThreadingHTTPServer(("127.0.0.1", 0), type("Slow", (Model,), {"delay": delay}))
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        yield f"http://127.0.0.1:{server.server_address[1]}/v1"
    finally:
        server.shutdown()
        server.server_close()
