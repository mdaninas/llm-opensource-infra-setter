#!/usr/bin/env python3
"""Run the published Linux dashboard directly in Google Cloud Shell."""

import argparse
import getpass
import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import tarfile
import tempfile


RELEASE = "https://github.com/mdaninas/llm-opensource-infra-setter/releases/latest/download"
PACKAGE = "llm-dashboard-linux-amd64.tar.gz"
IMAGE = "ghcr.io/mdaninas/llm-opensource-infra-setter:sha-"


def download(name, target):
    subprocess.run([
        "curl", "-q", "-fsSL", "--proto", "=https", "--retry", "3",
        "--connect-timeout", "15", "-o", str(target), f"{RELEASE}/{name}",
    ], check=True)


def copy_member(archive, name, target):
    member = archive.getmember(name)
    if not member.isfile() or not member.size:
        raise ValueError(f"Invalid release member: {name}")
    with archive.extractfile(member) as source, target.open("xb") as dest:
        shutil.copyfileobj(source, dest)


def install(folder):
    print("Downloading and verifying the dashboard release…", flush=True)
    with tempfile.TemporaryDirectory(dir=folder) as work:
        stage = Path(work)
        package = stage / PACKAGE
        checksum = stage / "checksum"
        download(PACKAGE + ".sha256", checksum)
        download(PACKAGE, package)
        digest = hashlib.sha256()
        with package.open("rb") as source:
            for chunk in iter(lambda: source.read(1024 * 1024), b""):
                digest.update(chunk)
        if checksum.read_text().strip() != f"{digest.hexdigest()}  {PACKAGE}":
            raise ValueError("Release checksum mismatch. Retry the download.")

        # Read only the application binary from the Docker image in the VM release.
        with tarfile.open(package) as bundle:
            copy_member(bundle, "llm-dashboard/images.tar", stage / "images.tar")
        binary = stage / "llm-dashboard"
        with tarfile.open(stage / "images.tar") as images:
            manifest = json.load(images.extractfile("manifest.json"))
            app, = [item for item in manifest
                    if any(tag.startswith(IMAGE) for tag in item.get("RepoTags") or [])]
            revision = next(tag[len(IMAGE):] for tag in app["RepoTags"] if tag.startswith(IMAGE))
            for layer in reversed(app["Layers"]):
                with images.extractfile(layer) as stream, tarfile.open(fileobj=stream) as fs:
                    if "usr/local/bin/llm-dashboard" in fs.getnames():
                        copy_member(fs, "usr/local/bin/llm-dashboard", binary)
                        break
            else:
                raise ValueError("Dashboard binary missing from the release.")
        binary.chmod(0o700)
        binary.replace(folder / binary.name)
        print(f"Installed dashboard commit {revision[:12]}.", flush=True)


def password_for(folder):
    path = folder / "password"
    if not path.exists():
        if not sys.stdin.isatty():
            raise ValueError("Run the launcher in an interactive Cloud Shell terminal.")
        password = getpass.getpass("Choose a dashboard password (at least 12 characters): ")
        if len(password.strip()) < 12 or password != getpass.getpass("Repeat password: "):
            raise ValueError("Passwords must match and contain at least 12 characters.")
        with path.open("x") as dest:
            dest.write(password)
    password = path.read_text()
    if not password.strip():
        raise ValueError(f"Empty password file: {path}")
    return password


def gcloud_value(*args):
    try:
        result = subprocess.run(["gcloud", *args, "--quiet"], stdin=subprocess.DEVNULL,
                                capture_output=True, text=True, timeout=30)
    except (OSError, subprocess.SubprocessError):
        return ""
    return result.stdout.strip() if result.returncode == 0 else ""


def authorize_google(project):
    """Authorize the Cloud Shell account once so the dashboard can use it without OAuth."""
    account = gcloud_value("config", "get-value", "account")
    if not account:
        print("Google Cloud is not connected. Run `gcloud auth login`, then restart the launcher.", flush=True)
        return
    try:
        # Cloud Shell may show an Authorize prompt the first time a session uses credentials.
        subprocess.run(["gcloud", "auth", "print-access-token", "--quiet", f"--account={account}"],
                       stdout=subprocess.DEVNULL, check=True, timeout=180)
    except (OSError, subprocess.SubprocessError):
        print(f"Google Cloud could not authorize {account}. Run `gcloud auth login`, "
              "then restart the launcher.", flush=True)
        return
    where = f" in project {project}" if project else ". Run `gcloud config set project PROJECT_ID` to choose a project"
    print(f"Google Cloud connected automatically as {account}{where}.", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--update", action="store_true", help="refresh the cached binary")
    parser.add_argument("--port", type=int, default=8080, help="Web Preview port")
    args = parser.parse_args()
    if not 2000 <= args.port <= 65000:
        parser.error("Web Preview requires a port between 2000 and 65000.")
    if platform.system() != "Linux" or platform.machine() != "x86_64":
        parser.error("Use an x86_64 Linux Cloud Shell session.")

    os.umask(0o077)
    folder = Path.home() / ".local" / "share" / "llm-dashboard"
    folder.mkdir(parents=True, exist_ok=True, mode=0o700)
    os.chdir(folder)
    binary = folder / "llm-dashboard"
    if args.update or not binary.is_file():
        install(folder)
    password = password_for(folder)
    project = (os.getenv("GOOGLE_CLOUD_PROJECT") or os.getenv("DEVSHELL_PROJECT_ID")
               or gcloud_value("config", "get-value", "project"))
    authorize_google(project)
    os.environ.update(
        APP_PASSWORD=password, DATA_DIR=str(folder / "data"),
        BIND=f"127.0.0.1:{args.port}", COOKIE_SECURE="true",
        GCP_ENABLE_POWER="false", GCP_FAKE="false", TRUST_PROXY="false",
        CLOUD_SHELL="true", LLM_CLOUDSHELL_PROJECT=project,
    )
    print(f"Open Web Preview on port {args.port}. Press Ctrl+C to stop the dashboard.", flush=True)
    os.execv(binary, [str(binary)])


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, tarfile.TarError, subprocess.CalledProcessError) as exc:
        sys.exit(f"Cannot start the dashboard: {exc}")
