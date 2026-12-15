"""Exercise the release installer with local packages and a temporary home."""

import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[1]
BASH = os.environ.get("BASH_EXE", "bash")
PACKAGE = "llm-dashboard-linux-amd64.tar.gz"
RELEASE = "https://github.com/mdaninas/llm-opensource-infra-setter/releases/latest/download"


class InstallTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix="dashboard install ")
        self.addCleanup(temp.cleanup)
        self.work = Path(temp.name)
        self.home = self.work / "home"
        self.home.mkdir()
        self.app = self.home / "llm-dashboard"
        self.calls = self.home / "calls.log"
        self.env = self.app / ".env"
        self.checksum = self.work / (PACKAGE + ".sha256")
        shutil.copyfile(ROOT / "install.sh", self.work / "install.sh")
        (self.work / "bin").mkdir()
        self.stub("uname", 'case "${1:--s}" in -m) echo x86_64 ;; -s) echo Linux ;; *) exit 91 ;; esac')
        self.stub("curl", """
if [[ ${!#} == "$TEST_RELEASE/install.sh" ]]; then
    cat "$HOME/../install.sh"
    [[ ! -e "$HOME/failed-script" ]] || exit 18
    exit 0
fi
while (( $# )); do
    case "$1" in
        --output|-o) dest=$2; shift ;;
        https://*) url=$1 ;;
    esac
    shift
done
case "$url" in
    "$TEST_RELEASE/$TEST_PACKAGE"|"$TEST_RELEASE/$TEST_PACKAGE.sha256") ;;
    *) exit 92 ;;
esac
if [[ -e "$HOME/failed-download" && "$url" == "$TEST_RELEASE/$TEST_PACKAGE" ]]; then
    echo partial > "$dest"
    exit 18
fi
cp "$HOME/../${url##*/}" "$dest"
""")
        self.make_package("first")

    def stub(self, name, body):
        script = self.work / "bin" / name
        script.write_text("#!/usr/bin/env bash\nset -eu\n" + body + "\n", newline="\n")
        script.chmod(0o700)

    def make_package(self, version):
        folder = self.work / "llm-dashboard"
        (folder / "deploy/gcp").mkdir(parents=True, exist_ok=True)
        for name in (".env.example", "docker-compose.yml", "Caddyfile", "images.tar", "deploy/gcp/setup-vm.sh"):
            (folder / name).write_text(version)
        (folder / "init.sh").write_text("""#!/usr/bin/env bash
set -eu
cd "$(dirname "$0")"
echo "${1:-no-argument}" >> "$HOME/calls.log"
[[ -f .env ]] || echo APP_PASSWORD=generated > .env
[[ ! -e "$HOME/fail-init" ]]
""", newline="\n")
        (folder / "init.sh").chmod(0o700)
        archive = self.work / PACKAGE
        with tarfile.open(archive, "w:gz") as bundle:
            bundle.add(folder, arcname=folder.name)
        digest = hashlib.sha256(archive.read_bytes()).hexdigest()
        self.checksum.write_text(f"{digest}  {PACKAGE}\n", newline="\n")

    def install(self, *args, success=True):
        # Run the copyable README command with local release assets.
        command = (ROOT / "README.md").read_text(encoding="utf-8").split("```bash\n", 1)[1].split("\n```", 1)[0]
        self.assertEqual(command, f'setup=$(curl -fsSL {RELEASE}/install.sh) && bash -c "$setup"')
        if args:
            command += ' -- "$@"'
        result = subprocess.run(
            [BASH, "--noprofile", "--norc", "-c",
             'export HOME="$PWD/home" PATH="$PWD/bin:$PATH"; ' + command,
             "install", *args],
            cwd=self.work, env=dict(os.environ, TEST_RELEASE=RELEASE, TEST_PACKAGE=PACKAGE),
            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
            text=True, timeout=30,
        )
        self.assertEqual(result.returncode == 0, success, result.stdout)
        return result.stdout

    def test_install_and_upgrade(self):
        self.install()
        self.assertEqual(self.calls.read_text().splitlines(), ["--local"])
        self.assertEqual((self.app / "images.tar").read_text(), "first")
        self.env.write_text("APP_PASSWORD=keep-this-value\nCADDY_SITE=llm.example.org\n")
        saved = self.env.read_bytes()
        self.make_package("second")
        self.assertNotIn("keep-this-value", self.install())
        self.assertEqual(self.calls.read_text().splitlines(), ["--local", "no-argument"])
        self.assertEqual((self.app / "images.tar").read_text(), "second")
        self.assertEqual(self.env.read_bytes(), saved)

    def test_domain_and_retry_after_init_failure(self):
        failure = self.home / "fail-init"
        failure.touch()
        self.install("llm.example.org", success=False)
        saved = self.env.read_bytes()
        failure.unlink()
        self.install()
        self.assertEqual(self.env.read_bytes(), saved)
        self.assertEqual(self.calls.read_text().splitlines(), ["llm.example.org", "no-argument"])

    def test_incomplete_download(self):
        (self.home / "failed-download").touch()
        self.install(success=False)
        self.assertFalse(self.calls.exists())
        self.assertFalse((self.app / "images.tar").exists())

    def test_failed_script_download_does_not_execute(self):
        (self.home / "failed-script").touch()
        self.install(success=False)
        self.assertFalse(self.calls.exists())
        self.assertFalse(self.app.exists())

    def test_checksum_mismatch_preserves_previous_installation(self):
        self.install("--local")
        saved = self.env.read_bytes()
        self.make_package("broken")
        self.checksum.write_text(f"{'0' * 64}  {PACKAGE}\n", newline="\n")
        self.install(success=False)
        self.assertEqual(self.calls.read_text().splitlines(), ["--local"])
        self.assertEqual((self.app / "images.tar").read_text(), "first")
        self.assertEqual(self.env.read_bytes(), saved)

    def test_refuse_git_checkout(self):
        (self.app / ".git").mkdir(parents=True)
        script = self.app / "init.sh"
        script.write_text("existing checkout")
        self.install(success=False)
        self.assertFalse(self.calls.exists())
        self.assertEqual(script.read_text(), "existing checkout")


if __name__ == "__main__":
    unittest.main()
