"""Embedded by vm-startup.sh. One authenticated handoff from the IAP tunnel."""
import base64
import hashlib
import hmac
import http.server
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time
import urllib.parse
import urllib.request

ROOT = Path("/var/lib/llmd-weights")


def report(stage):
    subprocess.run(["curl", "-fsS", "--max-time", "5", "--retry", "2", "-H",
                    "Metadata-Flavor: Google", "-X", "PUT", "--data", stage,
                    "http://metadata.google.internal/computeMetadata/v1/instance/guest-attributes/llmd/stage"],
                   check=True, stdout=subprocess.DEVNULL)


class Receive(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        length = int(self.headers.get("Content-Length", "0"))
        if (self.path != "/v1/hub-files" or not 0 < length <= 48 * 1024 ** 2 or
                not hmac.compare_digest(self.headers.get("Authorization", ""), "Bearer @KEY@")):
            self.send_error(403)
            return
        data = json.loads(self.rfile.read(length))
        if data["revision"] != "@REVISION@" or not 1 <= len(data["files"]) <= 128:
            self.send_error(400)
            return
        self.server.files = data["files"]
        self.send_response(204)
        self.end_headers()


def download(item):
    name = item["name"]
    if not re.fullmatch(r"[a-zA-Z0-9_.-]{1,200}", name) or ".." in name:
        raise ValueError()
    dest = ROOT / name
    tmp = ROOT / ".partial"
    digest = hashlib.sha256()
    with tmp.open("wb") as output:
        if "url" in item:
            url = urllib.parse.urlsplit(item["url"])
            if url.scheme != "https" or not url.hostname.endswith((".hf.co", ".huggingface.co")):
                raise ValueError()
            with urllib.request.urlopen(item["url"], timeout=120) as response:
                while block := response.read(1024 ** 2):
                    if output.tell() + len(block) > item["size"]:
                        raise ValueError()
                    output.write(block)
                    digest.update(block)
        else:
            block = base64.b64decode(item["data"], validate=True)
            output.write(block)
            digest.update(block)
        if output.tell() != item["size"] or (item.get("sha256") and digest.hexdigest() != item["sha256"]):
            raise ValueError()
    os.replace(tmp, dest)


def main():
    ROOT.mkdir(mode=0o700, exist_ok=True)
    with http.server.HTTPServer(("127.0.0.1", 11436), Receive) as server:
        server.timeout = 10
        server.files = None
        Path("/run/llmd-hub-ready").touch()
        report("authorizing")
        deadline = time.monotonic() + 600
        while server.files is None:
            if time.monotonic() >= deadline:
                return 2
            server.handle_request()
        Path("/run/llmd-hub-ready").unlink(missing_ok=True)
    report("downloading")
    for item in server.files:
        for attempt in range(3):
            try:
                download(item)
                break
            except OSError:
                if attempt == 2:
                    raise
                time.sleep(3)
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except Exception:
        # Exceptions can contain signed URLs. Do not copy them into serial logs.
        sys.exit(1)
