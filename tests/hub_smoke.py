"""Test the private VM receiver without a Hub token, cloud credentials or a GPU."""
from hashlib import sha256
from http.client import HTTPConnection
from http.server import HTTPServer
from io import BytesIO
import json
from pathlib import Path
from tempfile import TemporaryDirectory
from threading import Thread
from types import ModuleType
import unittest
from unittest.mock import patch


receiver = ModuleType("receiver")
source = (Path(__file__).resolve().parents[1] / "src/vm-receive.py").read_text(encoding="utf8")
exec(source.replace("@KEY@", "vm-secret").replace("@REVISION@", "pinned"), receiver.__dict__)


class HubFiles(unittest.TestCase):
    def test_one_private_handoff(self):
        with HTTPServer(("127.0.0.1", 0), receiver.Receive) as server:
            server.files = None
            for key, revision, status in (("other", "pinned", 403), ("vm-secret", "wrong", 400),
                                          ("vm-secret", "pinned", 204)):
                thread = Thread(target=server.handle_request, daemon=True)
                thread.start()
                conn = HTTPConnection(*server.server_address, timeout=3)
                conn.request("POST", "/v1/hub-files", json.dumps({"revision": revision, "files": [{}]}),
                             {"Authorization": "Bearer " + key})
                self.assertEqual(conn.getresponse().status, status)
                conn.close()
                thread.join(3)
                self.assertEqual(server.files, [{}] if status == 204 else None)

    def test_pinned_download_and_path_checks(self):
        with TemporaryDirectory() as directory:
            receiver.ROOT = root = Path(directory)
            receiver.download({"name": "config.json", "data": "e30=", "size": 2})
            self.assertEqual((root / "config.json").read_bytes(), b"{}")
            item = {"name": "model.safetensors", "size": 4, "sha256": sha256(b"test").hexdigest(),
                    "url": "https://us.aws.cdn.hf.co/file?signature=temp"}
            with patch("urllib.request.urlopen", return_value=BytesIO(b"test")) as request:
                receiver.download(item)
                request.assert_called_once_with(item["url"], timeout=120)
            self.assertEqual((root / item["name"]).read_bytes(), b"test")
            for change in [{"name": "../other"}, {"url": "https://other.example/file"},
                           {"size": 2}, {"size": 6}, {"sha256": "bad"}]:
                with patch("urllib.request.urlopen", return_value=BytesIO(b"test")), self.assertRaises(ValueError):
                    receiver.download({**item, **change})


if __name__ == "__main__":
    unittest.main()
