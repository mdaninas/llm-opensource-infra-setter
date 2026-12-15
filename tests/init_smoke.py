"""Test VM initialization in temporary directories, without root or a Docker daemon."""

import json
import hashlib
import os
from pathlib import Path
import re
import shutil
import subprocess
import tarfile
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[1]
BASH = os.environ.get("BASH_EXE", "bash")


class InitTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix="dashboard init ")
        self.addCleanup(temp.cleanup)
        self.vm = Path(temp.name)
        self.env = self.vm / ".env"
        for name in ("init.sh", ".env.example", "deploy/gcp/setup-vm.sh", "docker-compose.yml", "Caddyfile", "Dockerfile"):
            dst = self.vm / name
            dst.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(ROOT / name, dst)
        (self.vm / "bin").mkdir()
        self.stub("id", "echo 1000")
        self.stub("uname", "echo x86_64")
        self.stub("sudo", """
case "$1" in
    -v) exit 0 ;;
    env) [[ $2 == CADDYFILE_HASH=* && $3 == docker ]] || exit 91
         export "$2"; shift 2; exec "./bin/$@" ;;
    docker|systemctl) exec "./bin/$@" ;;
    *) exit 90 ;;
esac
""")
        self.stub("systemctl", '[[ "$*" == "enable --now docker" ]]')
        self.stub("docker", """
echo "${CADDYFILE_HASH:-} $*" >> docker.log
if [[ "$*" == *" up "* && -e fail-build ]]; then exit 42; fi
""")
        self.stub("curl", """
echo "$*" >> curl.log
if [[ ! -e retry ]]; then touch retry; exit 7; fi
echo '{"ok":true,"status":"ok"}'
""")
        self.stub("sleep", ":")

    def stub(self, name, body):
        script = self.vm / "bin" / name
        script.write_text("#!/usr/bin/env bash\nset -eu\n" + body + "\n", newline="\n")
        script.chmod(0o700)

    def run_init(self, *args, success=True):
        result = subprocess.run(
            [BASH, "--noprofile", "--norc", "-c",
             'export PATH="$PWD/bin:$PATH"; exec bash init.sh "$@"', "init", *args],
            cwd=self.vm, stdin=subprocess.DEVNULL, text=True,
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=40,
        )
        self.assertEqual(result.returncode == 0, success, result.stdout)
        return result.stdout

    def test_private_install_and_update(self):
        output = self.run_init("--local")
        config = self.env.read_text()
        password = re.search(r"^APP_PASSWORD=([a-f0-9]{48})$", config, re.M)[1]
        self.assertNotIn(password, output)
        if os.name != "nt":
            self.assertEqual(self.env.stat().st_mode & 0o777, 0o600)
        self.assertIn("CADDY_SITE=http://localhost", config)
        self.assertIn("CADDY_BIND=127.0.0.1", config)
        self.assertIn("COOKIE_SECURE=false", config)
        self.assertIn("ssh -N -L 18080:127.0.0.1:80", output)
        self.assertIn("http://localhost:18080/#instances", output)
        with self.env.open("a") as f:
            f.write("\n# user setting\nOTHER=$(touch should-not-run)\n")
        saved = self.env.read_bytes()
        with (self.vm / "Caddyfile").open("a") as f:
            f.write("\n# updated\n")
        self.assertNotIn(password, self.run_init())
        self.run_init("other.example.org", success=False)
        self.assertEqual(saved, self.env.read_bytes())
        self.assertFalse((self.vm / "should-not-run").exists())
        docker = (self.vm / "docker.log").read_text()
        self.assertEqual(docker.count("up -d --build"), 2)
        self.assertEqual(len(set(re.findall(r"^([a-f0-9]{64}) .* up ", docker, re.M))), 2)
        self.assertNotIn("down", docker)
        self.assertIn("http://localhost/api/health", (self.vm / "curl.log").read_text())

    def test_domain_and_retry(self):
        (self.vm / "fail-build").touch()
        self.run_init("LLM.example.org", success=False)
        self.assertFalse((self.vm / "curl.log").exists())
        config = self.env.read_text()
        self.assertIn("CADDY_SITE=llm.example.org", config)
        self.assertIn("CADDY_BIND=0.0.0.0", config)
        self.assertIn("COOKIE_SECURE=true", config)
        (self.vm / "fail-build").unlink()
        self.assertIn("https://llm.example.org/#instances", self.run_init())
        self.assertEqual(config, self.env.read_text())
        probes = (self.vm / "curl.log").read_text().splitlines()
        self.assertEqual(len(probes), 2)
        self.assertIn("--resolve llm.example.org:443:127.0.0.1", probes[-1])
        self.assertIn("https://llm.example.org/api/health", probes[-1])

    def test_reject_unsafe_settings(self):
        for bad in ["http://llm.org", "192.0.2.1", "a..org", "--wrong", "e.org\nVAR=x"]:
            self.run_init(bad, success=False)
            self.assertFalse(self.env.exists())
        self.env.write_text("APP_PASSWORD=\nCOOKIE_SECURE=false\n")
        self.run_init(success=False)
        self.env.write_text("APP_PASSWORD=fake\nCOOKIE_SECURE=false\nCADDY_BIND=0.0.0.0\n")
        self.run_init(success=False)
        self.assertFalse((self.vm / "docker.log").exists())

    def test_unhealthy_proxy(self):
        self.stub("curl", """echo '{"ok":false}'""")
        output = self.run_init("llm.example.org", success=False)
        self.assertIn("docker compose logs", output)
        self.assertIn("DNS", output)
        self.assertNotIn("Buka https://", output)

    def test_package_never_builds_or_pulls(self):
        (self.vm / "Dockerfile").unlink()
        self.run_init("--local", success=False)
        self.assertFalse((self.vm / "docker.log").exists())
        (self.vm / "images.tar").touch()
        self.run_init()
        saved = self.env.read_bytes()
        self.run_init()
        self.assertEqual(saved, self.env.read_bytes())
        docker = (self.vm / "docker.log").read_text()
        self.assertEqual(docker.count("image load --input images.tar"), 2)
        self.assertEqual(docker.count("up -d --no-build --pull never"), 2)
        self.assertNotIn("--build", docker)
        self.assertNotIn("down", docker)

    @unittest.skipUnless(shutil.which("docker"), "Docker CLI unavailable")
    def test_package_archive(self):
        shutil.copyfile(ROOT / "deploy/package-vm.sh", self.vm / "deploy/package-vm.sh")
        self.env.write_text("APP_PASSWORD=private-test-value\n")
        self.stub("docker", """
case "$1 $2" in
    "image inspect") echo linux/amd64 ;;
    "image tag") : ;;
    "image save") echo fake-image > "$4" ;;
    "compose "*) PATH=${PATH#*:}; exec docker "$@" ;;
    *) exit 91 ;;
esac
""")
        image = "ghcr.io/example/dashboard:sha-" + "a" * 40
        subprocess.run(
            [BASH, "--noprofile", "--norc", "-c",
             'export PATH="$PWD/bin:$PATH"; exec bash deploy/package-vm.sh "$1"', "test", image],
            cwd=self.vm, check=True, timeout=25,
        )
        archive = self.vm / "target/llm-dashboard-linux-amd64.tar.gz"
        checksum = Path(str(archive) + ".sha256").read_text().split()[0]
        self.assertEqual(hashlib.sha256(archive.read_bytes()).hexdigest(), checksum)
        with tarfile.open(archive) as bundle:
            self.assertEqual({item.name for item in bundle if item.isfile()}, {
                "llm-dashboard/" + name for name in (
                    ".env.example", "init.sh", "Caddyfile", "docker-compose.yml",
                    "deploy/gcp/setup-vm.sh", "images.tar",
                )
            })
            compose = bundle.extractfile("llm-dashboard/docker-compose.yml").read().decode()
            self.assertIn("image: " + image, compose)
            self.assertNotIn("build:", compose)

    @unittest.skipUnless(shutil.which("docker"), "Docker CLI unavailable")
    def test_compose_config(self):
        self.run_init("llm.example.org")
        env = os.environ.copy()
        for key in ("APP_PASSWORD", "CADDY_BIND", "CADDY_SITE", "COOKIE_SECURE"):
            env.pop(key, None)
        raw = subprocess.check_output(
            ["docker", "compose", "--env-file", ".env", "-f", "docker-compose.yml",
             "config", "--format", "json"], cwd=self.vm, env=env,
        )
        config = json.loads(raw)
        self.assertEqual(config["name"], "llm-dashboard")
        app = config["services"]["app"]
        self.assertEqual(app["environment"]["COOKIE_SECURE"], "true")
        self.assertEqual(app["volumes"][0]["target"], "/data")
        self.assertNotIn("ports", app)
        proxy = config["services"]["caddy"]
        self.assertEqual(proxy["environment"]["CADDY_SITE"], "llm.example.org")
        self.assertEqual({p["host_ip"] for p in proxy["ports"]}, {"0.0.0.0"})


if __name__ == "__main__":
    unittest.main()
