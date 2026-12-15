"""Check the Cloud Shell launcher with local release assets, without a GCP project."""

import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import patch
from urllib.request import Request
from urllib.error import URLError

from api_smoke import Client, free_port, stop

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))
import cloudshell


class CloudShellTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.home = Path(temp.name)
        self.folder = self.home / ".local/share/llm-dashboard"
        self.folder.mkdir(parents=True)
        self.binary = self.folder / "llm-dashboard"

    def test_bad_update_keeps_previous_install(self):
        self.binary.write_bytes(b"previous")
        with patch.object(cloudshell, "download", side_effect=lambda _, p: p.write_bytes(b"bad")):
            with self.assertRaisesRegex(ValueError, "checksum mismatch"):
                cloudshell.install(self.folder)
        self.assertEqual(self.binary.read_bytes(), b"previous")
        self.assertEqual(list(self.folder.iterdir()), [self.binary])

    def test_password_and_cached_restart(self):
        password = "test-only-password"
        with patch("sys.stdin.isatty", return_value=True), patch("getpass.getpass", return_value=password):
            self.assertEqual(cloudshell.password_for(self.folder), password)
        self.binary.touch()
        with patch("sys.argv", ["cloudshell.py", "--port", "8081"]), \
             patch.object(Path, "home", return_value=self.home), \
             patch("platform.system", return_value="Linux"), \
             patch("platform.machine", return_value="x86_64"), \
             patch("os.umask"), patch("os.chdir"), patch("os.execv") as run, \
             patch.dict(os.environ, GCP_ENABLE_POWER="true", GOOGLE_CLOUD_PROJECT="demo-project"):
            cloudshell.main()
            run.assert_called_once_with(self.binary, [str(self.binary)])
            self.assertEqual(os.environ["APP_PASSWORD"], password)
            self.assertEqual(os.environ["BIND"], "127.0.0.1:8081")
            self.assertEqual(os.environ["DATA_DIR"], str(self.folder / "data"))
            self.assertEqual(os.environ["COOKIE_SECURE"], "true")
            self.assertEqual(os.environ["GCP_ENABLE_POWER"], "false")
            self.assertEqual(os.environ["LLM_CLOUDSHELL_PROJECT"], "demo-project")

    def test_packaged_binary(self):
        assets = Path(os.environ.get("RELEASE_DIR", ROOT / "target"))
        with patch.object(cloudshell, "download", side_effect=lambda n, p: shutil.copyfile(assets / n, p)):
            cloudshell.install(self.folder)
        with self.binary.open("rb") as binary:
            self.assertEqual(binary.read(4), b"\x7fELF")
        if platform.system() != "Linux" or platform.machine() != "x86_64":
            self.skipTest("Extraction passed. Running the ELF requires Linux x86_64.")
        (self.folder / "password").write_text("test-only-password")
        gcloud = self.home / "gcloud"
        gcloud.write_text("""#!/bin/sh
set -eu
test "$*" = 'compute instances list --quiet --project demo-project --format=json(name,zone,machineType,status,creationTimestamp)'
echo '[{"name":"old","zone":"zones/demo-a","machineType":"types/e2-medium","status":"TERMINATED","creationTimestamp":"2025-01-01","metadata":"private"},
       {"name":"new","zone":"zones/demo-b","machineType":"types/g2-standard-8","status":"RUNNING","creationTimestamp":"2026-01-01"}]'
""")
        gcloud.chmod(0o700)
        port = free_port()
        proc = subprocess.Popen(
            [sys.executable, str(ROOT / "cloudshell.py"), "--port", str(port)],
            env=dict(os.environ, HOME=str(self.home), GOOGLE_CLOUD_PROJECT="demo-project",
                     PATH=str(self.home) + os.pathsep + os.environ["PATH"]), stdin=subprocess.DEVNULL,
        )
        self.addCleanup(stop, proc)
        client = Client(f"http://127.0.0.1:{port}")
        deadline = time.monotonic() + 15
        while proc.poll() is None and time.monotonic() < deadline:
            try:
                self.assertTrue(client.request("/api/health")["ok"])
                self.assertTrue(client.request("/api/auth/status")["enabled"])
                client.request("/api/conversations", status=401)
                self.assertTrue((self.folder / "data/dashboard.db").is_file())
                client.request("/api/cloud/instances", status=401)
                login = Request(client.root + "/api/auth/login", data=b'{"password":"test-only-password"}',
                                headers={"Content-Type": "application/json"})
                with client.http.open(login, timeout=5) as response:
                    cookie = response.headers["Set-Cookie"]
                self.assertIn("; Secure", cookie)
                result = client.request("/api/cloud/instances?project=other-project",
                                        headers={"Cookie": cookie.split(";")[0]})
                self.assertEqual(result["project"], "demo-project")
                self.assertEqual([v["name"] for v in result["instances"]], ["new", "old"])
                self.assertNotIn("private", str(result))
                return
            except URLError:
                time.sleep(0.1)
        self.fail(f"Dashboard failed to start (exit {proc.poll()})")


if __name__ == "__main__":
    unittest.main()
