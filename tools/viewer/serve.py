#!/usr/bin/env python3
"""Serve the replay viewer and the recordings, so you can watch in a browser.

The viewer is a single static HTML file with no dependencies, so this is only a
convenience: it gives the page a URL and a file list. Run it from the repo root:

    python3 tools/viewer/serve.py            # http://127.0.0.1:8000
    python3 tools/viewer/serve.py --port 9000

Then open the printed URL and pick a recording from the list. Use `?file=` to load
one directly, e.g. http://127.0.0.1:8000/?file=/out/wood.jsonl

Only binds to localhost by default: this serves a local file, not a service.
"""

import argparse
import http.server
import json
import os
import socketserver
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
OUT = os.path.join(ROOT, "out")
VIEWER = os.path.join(ROOT, "tools", "viewer", "index.html")


def recordings():
    if not os.path.isdir(OUT):
        return []
    found = []
    for name in sorted(os.listdir(OUT)):
        if name.endswith(".jsonl"):
            path = os.path.join(OUT, name)
            found.append((name, os.path.getsize(path)))
    return found


class Handler(http.server.SimpleHTTPRequestHandler):
    def __init__(self, *a, **kw):
        super().__init__(*a, directory=ROOT, **kw)

    def do_GET(self):
        if self.path in ("/", "/index.html"):
            try:
                with open(VIEWER, "rb") as fh:
                    body = fh.read()
            except FileNotFoundError:
                self.send_error(500, "viewer/index.html missing")
                return
            self.send_response(200)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        if self.path == "/recordings":
            body = json.dumps(
                [{"name": n, "bytes": s, "url": f"/out/{n}"} for n, s in recordings()]
            ).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        super().do_GET()

    def log_message(self, fmt, *args):
        # Quiet: this is a local viewer, not a server worth watching.
        pass


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--port", type=int, default=8000)
    ap.add_argument("--host", default="127.0.0.1")
    args = ap.parse_args()

    recs = recordings()
    if not recs:
        print("no recordings in out/ yet. make one with:", file=sys.stderr)
        print("  cargo run -p mcbot-sim --bin record -- out/wood.jsonl", file=sys.stderr)

    socketserver.TCPServer.allow_reuse_address = True
    with socketserver.TCPServer((args.host, args.port), Handler) as httpd:
        print(f"viewer:  http://{args.host}:{args.port}/")
        for name, size in recs:
            print(f"  {name:<24} {size/1024:8.1f} KiB   http://{args.host}:{args.port}/?file=/out/{name}")
        print("\nCtrl-C to stop.")
        try:
            httpd.serve_forever()
        except KeyboardInterrupt:
            print("\nstopped")


if __name__ == "__main__":
    main()
