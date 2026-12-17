"""Check the Cloud Shell launcher with local release assets, without a GCP project."""

from contextlib import redirect_stdout
import io
import json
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

# Stands in for the authorized Cloud Shell gcloud and records each call.
FAKE_GCLOUD = """#!/bin/sh
set -eu
echo "$*" >> "$(dirname "$0")/gcloud.log"
case "$*" in
  'services enable cloudbilling.googleapis.com compute.googleapis.com --project=demo-project --account=dev@example.com --quiet --format=none')
    exit 0 ;;
  'services enable compute.googleapis.com iap.googleapis.com --project=demo-project --account=dev@example.com --quiet --format=none')
    echo 'mock API permission denied' >&2
    exit 1 ;;
  'config get-value account --quiet') echo dev@example.com ;;
  'auth print-access-token --quiet --account=dev@example.com' | \\
  'auth print-access-token --account=dev@example.com --quiet') echo fake-access-token ;;
  'compute instances list --quiet --project demo-project --format=json(name,zone,machineType,status,creationTimestamp)')
    echo '[{"name":"old","zone":"zones/demo-a","machineType":"types/e2-medium","status":"TERMINATED","creationTimestamp":"2025-01-01","metadata":"private"},
           {"name":"new","zone":"zones/demo-b","machineType":"types/g2-standard-8","status":"RUNNING","creationTimestamp":"2026-01-01"}]' ;;
  *) exit 1 ;;
esac
"""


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
             patch.object(cloudshell, "authorize_google") as authorize, \
             patch.dict(os.environ, GCP_ENABLE_POWER="true", GOOGLE_CLOUD_PROJECT="demo-project"):
            cloudshell.main()
            run.assert_called_once_with(self.binary, [str(self.binary)])
            authorize.assert_called_once_with("demo-project")
            self.assertEqual(os.environ["CLOUD_SHELL"], "true")
            self.assertEqual(os.environ["APP_PASSWORD"], password)
            self.assertEqual(os.environ["BIND"], "127.0.0.1:8081")
            self.assertEqual(os.environ["DATA_DIR"], str(self.folder / "data"))
            self.assertEqual(os.environ["COOKIE_SECURE"], "true")
            self.assertEqual(os.environ["GCP_ENABLE_POWER"], "false")
            self.assertEqual(os.environ["LLM_CLOUDSHELL_PROJECT"], "demo-project")

    def fake_gcloud(self):
        gcloud = self.home / "gcloud"
        gcloud.write_text(FAKE_GCLOUD)
        gcloud.chmod(0o700)
        return self.home / "gcloud.log"

    def test_authorizes_cloud_shell_account_without_printing_token(self):
        log = self.fake_gcloud()
        output = io.StringIO()
        with patch.dict(os.environ, PATH=str(self.home) + os.pathsep + os.environ["PATH"]), \
             redirect_stdout(output):
            cloudshell.authorize_google("demo-project")
        self.assertIn("connected automatically as dev@example.com in project demo-project", output.getvalue())
        self.assertNotIn("fake-access-token", output.getvalue())
        self.assertIn("auth print-access-token --quiet --account=dev@example.com", log.read_text())

    def test_packaged_binary(self):
        assets = Path(os.environ.get("RELEASE_DIR", ROOT / "target"))
        with patch.object(cloudshell, "download", side_effect=lambda n, p: shutil.copyfile(assets / n, p)):
            cloudshell.install(self.folder)
        with self.binary.open("rb") as binary:
            self.assertEqual(binary.read(4), b"\x7fELF")
        if platform.system() != "Linux" or platform.machine() != "x86_64":
            self.skipTest("Extraction passed. Running the ELF requires Linux x86_64.")
        (self.folder / "password").write_text("test-only-password")
        log = self.fake_gcloud()
        port = free_port()
        # Google API calls fail fast through a closed proxy port instead of leaving the runner.
        proxy = f"http://127.0.0.1:{free_port()}"
        proc = subprocess.Popen(
            [sys.executable, str(ROOT / "cloudshell.py"), "--port", str(port)],
            env=dict(os.environ, HOME=str(self.home), GOOGLE_CLOUD_PROJECT="demo-project", WEB_HOST="cs-test.cloudshell.dev",
                     HTTPS_PROXY=proxy, https_proxy=proxy, NO_PROXY="127.0.0.1,localhost",
                     no_proxy="127.0.0.1,localhost",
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
                session = {"Cookie": cookie.split(";")[0]}
                preview = {**session, "Origin": f"https://{port}-cs-test.cloudshell.dev"}
                catalog = client.request("/api/cloud/vms", headers=preview)
                self.assertEqual((catalog["project"], catalog["account"]), ("demo-project", "dev@example.com"))
                vm = {"project": "demo-project", "name": "llm-test", "zone": "asia-southeast2-a",
                      "model": catalog["models"][0]["id"], "cpu": 2, "disk": 30, "confirm": False}
                client.request("/api/cloud/vms", "POST", vm, status=400, headers=preview)
                plan = client.request("/api/cloud/vm-plan", "POST", {"model": vm["model"]}, headers=preview)
                self.assertTrue(any(item["gpu"] == "NVIDIA L4" for item in plan["options"]))
                check = {"project": vm["project"], "machine": "g2-standard-4", "zone": vm["zone"]}
                client.request("/api/cloud/vm-check", "POST", check, status=400, headers=preview)
                client.request("/api/cloud/vm-check", "POST", {**check, "project": "other-project",
                               "zone": "us-central1-a"}, status=400, headers=preview)
                enable = "/api/cloud/vm-check/enable"
                client.request(enable, "POST", {**vm, "project": "other-project", "confirm": True}, status=400, headers=preview)
                self.assertNotIn("services enable cloudbilling", log.read_text())
                self.assertTrue(client.request(enable, "POST", {**vm, "confirm": True}, headers=preview)["enabled"])
                client.request("/api/cloud/vms", "POST", {**vm, "confirm": True, "machine": "n1-standard-4",
                               "cpu": 4, "disk": 60, "zone": "asia-southeast2-c"}, status=400, headers=preview)
                client.request("/api/cloud/vms", "POST", {**vm, "confirm": True, "project": "other-project"},
                               status=400, headers=preview)
                self.assertFalse(client.request("/api/cloud/vms", headers=preview)["deployments"])
                for path in ("/api/cloud/projects/demo-project/enable", "/api/cloud/models", enable):
                    body = {"confirm": False, "project": "demo-project", "region": "asia-southeast2",
                            "model": "qwen2.5:0.5b", "service": "test-model"}
                    for headers in (preview, {**preview, "Sec-Fetch-Site": "same-origin"}):
                        error = client.request(path, "POST", body, status=400, headers=headers)
                        self.assertIn("Konfirmasikan", error["error"])
                    for extra in ({"Origin": f"https://{port}-other.cloudshell.dev"},
                                  {"Origin": f"https://{port+1}-cs-test.cloudshell.dev"},
                                  {"Sec-Fetch-Site": "same-site"}, {"Sec-Fetch-Site": "cross-site"}):
                        client.request(path, "POST", body, status=403, headers={**preview, **extra})
                result = client.request("/api/cloud/instances?project=other-project", headers=session)
                self.assertEqual(result["project"], "demo-project")
                self.assertEqual([v["name"] for v in result["instances"]], ["new", "old"])
                self.assertNotIn("private", str(result))
                # Cloud Run uses the Cloud Shell account without an OAuth client.
                auth = client.request("/api/cloud/models", headers=session)["auth"]
                self.assertEqual((auth["source"], auth["available"]), ("gcloud", True))
                self.assertEqual((auth["account"], auth["project"]), ("dev@example.com", "demo-project"))
                self.assertFalse(auth["oauth"]["configured"])
                projects = client.request("/api/cloud/projects", headers=session)
                self.assertEqual([p["id"] for p in projects["projects"]], ["demo-project"])
                self.assertIn("auth print-access-token --account=dev@example.com --quiet", log.read_text())
                self.assertNotIn("fake-access-token", json.dumps(projects))
                # Only the local fake gcloud is on this test's command path.
                created = client.request("/api/cloud/vms", "POST", {**vm, "confirm": True}, headers=preview)
                self.assertEqual(created["status"], "creating")
                self.assertNotIn("secret", created)
                def wait_for_status(expected):
                    until = time.monotonic() + 15
                    while time.monotonic() < until:
                        rows = client.request("/api/cloud/vms", headers=preview)["deployments"]
                        if not rows and expected == "removed":
                            return
                        if rows and rows[0]["status"] == expected:
                            return rows[0]
                        time.sleep(0.25)
                    self.fail(f"Missing VM state {expected}: {rows}")
                self.assertIn("mock API permission denied", wait_for_status("failed")["message"])
                client.request(f"/api/cloud/vms/{created['id']}/delete", "POST",
                               {"confirm": True, "name": vm["name"]}, headers=preview)
                wait_for_status("removed")
                self.assertNotIn("compute instances create", log.read_text())
                return
            except URLError:
                time.sleep(0.1)
        self.fail(f"Dashboard failed to start (exit {proc.poll()})")


if __name__ == "__main__":
    unittest.main()
