-- The localhost HTTP bridge, cptui's receiver.py (Stage 13e: the same
-- program the Greed plugin runs, embedded, as a bundled plugin has no
-- folder on disk; run as `python3 -u -c <this> --port N`).
return [=====[
#!/usr/bin/env python3
"""Localhost HTTP <-> editor JSON-RPC bridge (cptui's, as Greed and Dragon run it).
Standard library only. No workspace writes or compilation happen here;
requests are dispatched to the Luau plugin. Closing stdin shuts the listener.
"""
import argparse
import itertools
import json
import queue
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

MAX_BODY = 20 * 1024 * 1024
output_lock = threading.Lock()
pending_lock = threading.Lock()
pending = {}
ids = itertools.count(1)


def send(message):
    with output_lock:
        sys.stdout.write(json.dumps(message, separators=(",", ":")) + "\n")
        sys.stdout.flush()


def dispatch(request):
    ident = next(ids)
    answer = queue.Queue(maxsize=1)
    with pending_lock:
        pending[ident] = answer
    try:
        send({"jsonrpc": "2.0", "id": ident, "method": "http", "params": request})
        response = answer.get(timeout=90)
        if "error" in response:
            return {"status": 500, "body": "Receiver request failed"}
        return response.get("result") or {"status": 500, "body": "No response"}
    except queue.Empty:
        return {"status": 504, "body": "Editor did not answer in time"}
    finally:
        with pending_lock:
            pending.pop(ident, None)


class Server(ThreadingHTTPServer):
    daemon_threads = True
    allow_reuse_address = True
    slots = threading.BoundedSemaphore(16)


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.0"

    def log_message(self, *_args):
        pass

    def setup(self):
        super().setup()
        self.connection.settimeout(15)

    def reply(self, status, body="", headers=None):
        data = body.encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Connection", "close")
        self.send_header("Content-Type", "application/json; charset=utf-8")
        for name, value in (headers or {}).items():
            self.send_header(name, str(value))
        self.end_headers()
        self.wfile.write(data)

    def handle_request(self):
        if not self.server.slots.acquire(blocking=False):
            self.reply(503, "Too many receiver requests")
            return
        try:
            host = self.headers.get("Host", "")
            expected = {f"127.0.0.1:{self.server.server_port}", f"localhost:{self.server.server_port}"}
            if host not in expected:
                self.reply(403, "Localhost Host header required")
                return
            path = self.path.split("?", 1)[0]
            if self.command == "GET" and path == "/health":
                self.reply(200, '{"receiver":"cptui-dragon"}')
                return
            if path not in {"/", "/solutions", "/solutions/progress"}:
                self.reply(404, "Not found")
                return
            if self.headers.get("Transfer-Encoding"):
                self.reply(400, "Chunked requests are not supported")
                return
            try:
                length = int(self.headers.get("Content-Length", "0"))
            except ValueError:
                self.reply(400, "Invalid Content-Length")
                return
            if length < 0 or length > MAX_BODY:
                self.reply(413, "Request body too large")
                return
            body = self.rfile.read(length)
            if len(body) != length:
                self.reply(400, "Incomplete body")
                return
            try:
                text = body.decode("utf-8")
            except UnicodeDecodeError:
                self.reply(400, "Body must be UTF-8")
                return
            result = dispatch({"method": self.command, "path": path,
                               "headers": {k.lower(): v for k, v in self.headers.items()},
                               "body": text})
            self.reply(result.get("status", 500), result.get("body", ""), result.get("headers", {}))
        finally:
            self.server.slots.release()

    do_POST = handle_request
    do_OPTIONS = handle_request
    do_GET = handle_request


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--port", type=int, default=27121)
    args = parser.parse_args()
    server = Server(("127.0.0.1", args.port), Handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        for line in sys.stdin:
            try:
                message = json.loads(line)
            except (ValueError, TypeError):
                continue
            if message.get("method") == "ping":
                send({"jsonrpc": "2.0", "id": message["id"], "result": {"port": server.server_port}})
            elif "method" in message:
                if "id" in message:
                    send({"jsonrpc": "2.0", "id": message["id"],
                          "error": {"code": -32601, "message": "Unknown method"}})
            elif "id" in message:
                with pending_lock:
                    target = pending.get(message["id"])
                    if target is not None:
                        try:
                            target.put_nowait(message)
                        except queue.Full:
                            pass
    finally:
        server.shutdown()
        server.server_close()


if __name__ == "__main__":
    main()
]=====]
