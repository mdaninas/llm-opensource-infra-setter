"""Exercise the public HTTP interface against fresh local mock and dashboard processes.

Build with cargo build --locked --bin llm-dashboard --example mock_llm,
then run python tests/api_smoke.py. Supply --dashboard and --mock for other builds.
"""

import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
import csv
from http.cookiejar import CookieJar
import io
import json
import os
from pathlib import Path
import secrets
import socket
import subprocess
import tempfile
import time
from urllib.error import HTTPError, URLError
from urllib.parse import parse_qs, urlencode, urlsplit
from urllib.request import build_opener, HTTPCookieProcessor, ProxyHandler, Request


def free_port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


class Client:
    def __init__(self, root):
        self.root = root
        self.http = build_opener(ProxyHandler({}), HTTPCookieProcessor(CookieJar()))

    def request(self, path, method="GET", body=None, status=200, headers=None):
        request = Request(self.root + path, method=method, headers=headers or {})
        if body is not None:
            request.data = json.dumps(body).encode()
            request.add_header("Content-Type", "application/json")
        try:
            response = self.http.open(request, timeout=10)
        except HTTPError as error:
            response = error
        with response:
            raw = response.read().decode("utf-8-sig")
            assert response.status == status, (method, path, response.status, raw[:800])
            kind = response.headers.get_content_type()
            if kind == "application/json":
                return json.loads(raw)
            if kind == "text/event-stream":
                return [json.loads(line[5:]) for line in raw.splitlines() if line.startswith("data:")]
            return raw


def stop(process):
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait(timeout=5)


def launch(stack, folder, binary, bind_var, readiness, **settings):
    port = free_port()
    bind = f"127.0.0.1:{port}"
    env = {**os.environ, **settings, bind_var: bind, "NO_PROXY": "127.0.0.1,localhost"}
    log = stack.enter_context((folder / f"server-{port}.log").open("w+b"))
    proc = subprocess.Popen([str(binary)], cwd=folder, env=env, stdout=log, stderr=subprocess.STDOUT)
    stack.callback(stop, proc)
    client = Client("http://" + bind)
    deadline = time.monotonic() + 15
    while proc.poll() is None and time.monotonic() < deadline:
        try:
            client.request(readiness)
            return client
        except (URLError, TimeoutError):
            time.sleep(0.1)
    log.seek(0)
    raise RuntimeError(f"{binary.name} failed to start (exit {proc.poll()}): {log.read().decode(errors='replace')}")


def wait_batch(client, batch_id):
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        row = client.request("/api/batch/" + batch_id)
        if row["status"] != "running":
            return row
        time.sleep(0.1)
    raise AssertionError(f"Batch {batch_id} timed out")


def check_oauth(api):
    origin = {"Origin": api.root}
    config = {
        "client_id": "123-workspace-test.apps.googleusercontent.com",
        "client_secret": "only-for-offline-tests",
        "redirect_uri": api.root + "/oauth/google/callback",
    }
    api.request("/api/cloud/oauth/configure", "POST", config, headers=origin)
    status = api.request("/api/cloud/models")["auth"]["oauth"]
    assert status["configured"] and not status["connected"]
    assert config["client_secret"] not in json.dumps(status)
    api.request("/api/cloud/oauth/start", "POST", {"confirm": False}, status=400, headers=origin)
    start = api.request("/api/cloud/oauth/start", "POST", {"confirm": True}, headers=origin)
    target = urlsplit(start["url"])
    options = parse_qs(target.query)
    assert target.scheme == "https" and target.hostname == "accounts.google.com"
    assert options["code_challenge_method"] == ["S256"] and options["code_challenge"][0]
    assert options["redirect_uri"] == [config["redirect_uri"]]
    assert config["client_secret"] not in start["url"]
    # Google consent cancellation exercises the callback and single-use state offline.
    callback = config["redirect_uri"] + "?" + urlencode({
        "state": options["state"][0], "error": "access_denied",
    })
    for expected in ("denied", "expired"):
        with api.http.open(callback, timeout=5) as response:
            assert parse_qs(urlsplit(response.geturl()).query)["google_auth"] == [expected]
    api.request("/api/cloud/oauth/disconnect", "POST", {"confirm": True}, headers=origin)
    api.request("/api/cloud/projects/1234/setup", status=400)
    api.request("/api/cloud/projects/smoke-test/enable", "POST", {"confirm": False}, status=400)


def check_api(api, mock, legacy, password):
    call = api.request
    call("/api/providers", status=401)
    call("/api/cloud/models", status=401)
    call("/api/cloud/vms", status=401)
    call("/api/cloud/instances", status=401)
    assert call("/api/auth/status")["enabled"]
    call("/api/auth/login", "POST", {"password": "invalid"}, status=401)
    call("/api/auth/login", "POST", {"password": password})
    assert call("/api/auth/status")["authenticated"]

    cloud = call("/api/cloud/models")
    call("/api/cloud/instances?project=1234", status=400)
    call("/api/cloud/instances", status=403, headers={"Origin": "https://other.example"})
    check_oauth(api)
    assert cloud["deployments"] == [] and "asia-southeast2" in cloud["regions"]
    assert any(m["id"] == "qwen2.5:0.5b" for m in cloud["presets"])
    # Exercise the public input guards without ever creating a Google resource.
    deployment = {"project": "smoke-test", "service": "test-model", "region": "asia-southeast2",
                  "model": "qwen2.5:0.5b", "confirm": False}
    call("/api/cloud/models", "POST", deployment, status=400)
    call("/api/cloud/models", "POST", {**deployment, "confirm": True, "model": "invalid"}, status=400)
    call("/api/cloud/models", "POST", deployment, status=403, headers={"Origin": "https://other.example"})
    # A proxy such as Cloud Shell Web Preview can rewrite Host, so the browser's Sec-Fetch-Site decides.
    proxied = {"Origin": "https://8080-cs-preview.cloudshell.dev", "Sec-Fetch-Site": "same-origin"}
    vm_catalog = call("/api/cloud/vms")
    assert not vm_catalog["deployments"] and len(vm_catalog["models"]) >= 4
    plan = call("/api/cloud/vm-plan", "POST", {"model": vm_catalog["models"][0]["id"]}, headers=proxied)
    assert plan["format"] == "GGUF" and any(o["gpu"] == "NVIDIA T4" for o in plan["options"])
    alt = call("/api/cloud/vm-gguf", "POST", {"model": vm_catalog["models"][0]["id"]}, headers=proxied)
    assert alt["model"] == plan["model"] and any(not o["gpu"] for o in alt["options"])
    call("/api/cloud/vm-gguf", "POST", {"model": "https://example.org/team/model"}, status=400)
    call("/api/cloud/vm-gguf", "POST", {"model": "demo/test"}, status=403, headers={"Sec-Fetch-Site": "cross-site"})
    call("/api/cloud/vm-plan", "POST", {"model": "https://example.org/team/model"}, status=400)
    invalid_hub = {"token": "invalid-hub-key"}
    assert invalid_hub["token"] not in str(call("/api/cloud/hf-hub", "POST", invalid_hub, status=400, headers=proxied))
    call("/api/cloud/hf-hub", "POST", invalid_hub, status=403, headers={"Origin": "https://other.example"})
    call("/api/cloud/hf-hub", "DELETE", status=403, headers={"Origin": "https://other.example"})
    gpu = {"project": "smoke-test", "zone": "us-central1-a", "machine": "g2-standard-4"}
    call("/api/cloud/vm-check", "POST", gpu, status=400, headers=proxied)
    quota = "/api/cloud/gpu-quota/"
    call(quota + "status", "POST", gpu, status=400, headers=proxied)
    call(quota + "status", "POST", gpu, status=403, headers={**proxied, "Sec-Fetch-Site": "cross-site"})
    contact = {**gpu, "email": "test@example.com", "reason": "Test inference", "confirm": True}
    increase = {**contact, "scope": "regional", "target": 1}
    both = {**contact, "global": 2, "regional": 1}
    for action, payload, invalid_limits in [
        ("request", increase, [{"scope": "other"}, {"target": 0}, {"target": 2**31}]),
        ("request-both", both, [{scope: n} for scope in ("global", "regional") for n in (0, 2**31)]),
    ]:
        offline = call(quota + action, "POST", payload, status=400, headers=proxied)
        assert "Cloud Shell" in offline["error"]
        for invalid in (*invalid_limits, {"email": "invalid"}, {"reason": "  "}, {"reason": "x" * 1001},
                        {"machine": "e2-standard-4"}, {"zone": "invalid"}):
            result = call(quota + action, "POST", {**payload, **invalid}, status=400, headers=proxied)
            assert result["error"] != offline["error"], (action, invalid)
    vm_request = {"project": "smoke-test", "name": "llm-test", "zone": "asia-southeast2-a",
                  "model": vm_catalog["models"][0]["id"], "cpu": 2, "disk": 30, "confirm": False}
    call("/api/providers", "POST", {"id": "gcp-vm-reserved", "name": "Invalid"}, status=400)
    for path, body in [("/api/cloud/models", deployment), ("/api/cloud/projects/smoke-test/enable", {"confirm": False}),
                       (quota + "enable", {"project": gpu["project"], "confirm": False}),
                       (quota + "request", {**increase, "scope": "global", "confirm": False}),
                       (quota + "request-both", {**both, "confirm": False}),
                       ("/api/cloud/vm-check/enable", vm_request), ("/api/cloud/vms", vm_request)]:
        response = call(path, "POST", body, status=400, headers=proxied)
        assert "Konfirmasikan" in response["error"]
        for site in ("same-site", "cross-site", "none"):
            call(path, "POST", body, status=403, headers={**proxied, "Sec-Fetch-Site": site})
    assert not any(p["id"] in ("demo-lokal", "ollama") for p in call("/api/providers"))

    provider = {
        "id": "local-test", "name": "Mock", "base_url": mock.root + "/v1",
        "api_key": "test-private-key", "extra_headers": {"X-Test-Token": "test-private-header"},
    }
    pid = call("/api/providers", "POST", provider)["id"]
    path = "/api/providers/" + pid
    updated = call(path, "PUT", {"name": "Local mock", "models": ["manual"]})
    assert updated["has_key"] and updated["name"] == "Local mock"
    public = json.dumps(call("/api/providers"))
    assert provider["api_key"] not in public and "test-private-header" not in public
    assert set(call(path + "/models")["models"]) == {"manual", "mock-chat", "mock-reasoner"}
    assert call(path + "/test", "POST")["ok"]
    call("/api/providers/huggingface", "DELETE", status=400)
    call("/api/providers", "POST", {**provider, "id": "ollama"}, status=400)

    messages = [{"role": "user", "content": "Berapa hasil 17 × 23?"}]
    conv = call("/api/conversations", "POST", {"title": "Test", "messages": messages})
    cid = conv["id"]
    conv_path = "/api/conversations/" + cid
    chat = {"provider_id": pid, "model": "mock-reasoner", "messages": messages, "ref_id": cid}
    managed = {**chat, "provider_id": "gcp-vm-unavailable"}
    call("/api/conversations", "POST", managed, status=400)
    call(conv_path, "PUT", managed, status=400)
    call("/api/chat/stream", "POST", managed, status=400)
    call("/api/conversations?vm=unavailable", status=404)
    call("/api/conversations?vm=unavailable", status=403, headers={"Sec-Fetch-Site": "cross-site"})
    call("/api/chat/stream?vm=unavailable", "POST", chat, status=404)
    events = call("/api/chat/stream", "POST", chat)
    assert events[0]["type"] == "start"
    deltas = [e for e in events if e["type"] == "delta"]
    done = events[-1]
    assert done["type"] == "done" and done["content"] == "391"
    assert "".join(e["content"] for e in deltas) == done["content"]
    assert done["reasoning"] and "".join(e["reasoning"] for e in deltas) == done["reasoning"]
    assert done["metrics"]["ttft_ms"] > 0 and not done["metrics"]["usage_estimated"]
    messages.append({"role": "assistant", "content": done["content"], "metrics": done["metrics"]})
    saved = call(conv_path, "PUT", {"messages": messages, "pinned": True})
    assert saved["pinned"] and saved["messages"] == call(conv_path)["messages"] == messages
    assert call("/api/conversations")[0]["id"] == cid

    older = call("/api/providers", "POST", {"name": "Legacy", "base_url": legacy.root + "/v1"})
    old_id = older["id"]
    legacy_chat = {**chat, "provider_id": old_id, "model": "mock-chat", "mode": "arena"}
    legacy_done = call("/api/chat/stream", "POST", legacy_chat)[-1]
    assert legacy_done["type"] == "done" and legacy_done["metrics"]["usage_estimated"]
    assert not next(p for p in call("/api/providers") if p["id"] == old_id)["use_stream_usage"]
    error = call("/api/chat/stream", "POST", {**chat, "model": "nonexistent"})[-1]
    assert error["type"] == "error" and error["metrics"]["status"] == "error"
    long_chat = {**chat, "ref_id": "interrupted", "messages": [{"role": "user", "content": "test " * 400}]}
    request = Request(api.root + "/api/chat/stream", data=json.dumps(long_chat).encode(),
                      headers={"Content-Type": "application/json"})
    with api.http.open(request, timeout=5) as response:
        for line in response:
            if line.startswith(b"data:") and json.loads(line[5:])["type"] == "start":
                break
    deadline = time.monotonic() + 5
    while not any(r["ref_id"] == "interrupted" and r["status"] == "aborted" for r in call("/api/runs")):
        assert time.monotonic() < deadline, "Closing SSE must cancel and record the upstream run"
        time.sleep(0.1)

    targets = [{"provider_id": pid, "model": "mock-reasoner"}, {"provider_id": old_id, "model": "mock-chat"}]
    call("/api/arena/vote", "POST", {"prompt": "Test", "contenders": targets, "winner": 1})
    cases = [
        {"prompt": "17 × 23", "check": "exact", "expected": "391"},
        {"prompt": '=SUM(2,3),"hi"\nnext', "check": "contains", "expected": "next"},
    ]
    sid = call("/api/suites", "POST", {"name": "Smoke suite", "cases": cases})["id"]
    suite_path = "/api/suites/" + sid
    assert call(suite_path)["cases"] == cases
    assert call(suite_path, "PUT", {"description": "edited"})["description"] == "edited"
    assert sid in [s["id"] for s in call("/api/suites")]
    batch_spec = {"suite_id": sid, "targets": targets, "concurrency": 2}
    batch_id = call("/api/batch", "POST", batch_spec)["id"]
    batch_path = "/api/batch/" + batch_id
    batch = wait_batch(api, batch_id)
    assert batch["status"] == "done" and batch["completed"] == batch["total"] == 4
    assert len(batch["results"]) == 4 and all(row["passed"] for row in batch["results"])
    result_path = "/api/batch/results/" + batch["results"][0]["id"]
    call(result_path, "PATCH", {"rating": 10}, status=400)
    edited = call(result_path, "PATCH", {"rating": 3, "passed": False})
    assert edited["rating"] == 3 and edited["passed"] is False
    exported = list(csv.DictReader(io.StringIO(call(batch_path + "/export.csv"))))
    assert len(exported) == 4 and any(r["prompt"] == "'" + cases[1]["prompt"] for r in exported)
    assert any(r["rating"] == "3" for r in exported)
    assert call("/api/batch")[0]["id"] == batch_id
    cancel_id = call("/api/batch", "POST", {**batch_spec, "concurrency": 1})["id"]
    assert call("/api/batch/" + cancel_id + "/cancel", "POST")["status"] == "cancelled"

    stats = call("/api/stats?days=7&tz_offset_min=420")
    assert len(stats["daily"]) == 7 and sum(d["runs"] for d in stats["daily"]) >= 7
    model = next(m for m in stats["models"] if m["model"] == "mock-reasoner")
    assert model["runs"] >= 3 and model["total_tokens"] > 0 and model["p95_latency_ms"] >= model["p50_latency_ms"] > 0
    assert next(r for r in stats["arena"] if r["provider_id"] == old_id)["win_rate"] == 100
    filtered = call("/api/runs?model=mock-chat&limit=1")
    assert len(filtered) == 1 and filtered[0]["model"] == "mock-chat"
    assert "cpu_percent" in call("/api/system")
    vm = call("/api/vm")
    assert vm["on_gce"] and vm["fake"] and vm["status"] == "RUNNING"
    idle = call("/api/vm/autostop", "PUT", {"enabled": True, "idle_minutes": 10})
    assert idle["enabled"] and idle["idle_minutes"] == 10
    assert call("/api/vm/keepalive", "POST")["seconds_until_stop"] > 595
    call("/api/vm/stop", "POST", {"confirm": "NO"}, status=400)
    assert call("/api/vm/stop", "POST", {"confirm": "STOP"})["fake"]
    assert call("/api/vm")["status"] == "STOPPING"

    for entity in [conv_path, batch_path, "/api/batch/" + cancel_id, suite_path]:
        call(entity, "DELETE")
        call(entity, status=404)
    call(result_path, "PATCH", {"rating": 4}, status=404)
    assert call("/api/runs", "DELETE")["deleted"] >= 7 and not call("/api/runs")
    moved = call(path, "PUT", {"base_url": legacy.root + "/v1"})
    assert not moved["has_key"]
    call(path, "DELETE")
    call("/api/providers/" + old_id, "DELETE")
    assert not any(p["id"] in [pid, old_id] for p in call("/api/providers"))
    call("/api/auth/logout", "POST")
    assert not call("/api/auth/status")["authenticated"]
    call("/api/vm", status=401)
    def rejected_attempt(index):
        client = Client(api.root)
        # The directly exposed binary must use the socket peer for rate limits.
        request = Request(api.root + "/api/auth/login", data=b'{"password":"invalid"}',
                          headers={"Content-Type": "application/json", "X-Forwarded-For": f"192.0.2.{index + 1}"})
        try:
            with client.http.open(request, timeout=5):
                raise AssertionError("Incorrect password accepted")
        except HTTPError as error:
            with error:
                return error.code

    with ThreadPoolExecutor(max_workers=12) as pool:
        attempts = list(pool.map(rejected_attempt, range(20)))
    assert attempts.count(401) == 10 and attempts.count(429) == 10, attempts
    call("/api/auth/login", "POST", {"password": password}, status=429)


def main():
    root = Path(__file__).resolve().parents[1]
    build = Path(os.environ.get("CARGO_TARGET_DIR", root / "target")) / "debug"
    ext = ".exe" if os.name == "nt" else ""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dashboard", type=Path, default=build / ("llm-dashboard" + ext))
    parser.add_argument("--mock", type=Path, default=build / "examples" / ("mock_llm" + ext))
    args = parser.parse_args()
    for path in (args.mock, args.dashboard):
        if not path.is_file():
            parser.error(f"Missing {path}. Build the example and dashboard first.")
    with tempfile.TemporaryDirectory(prefix="llm-api-") as temp, ExitStack() as stack:
        folder = Path(temp)
        mock = launch(stack, folder, args.mock.resolve(), "MOCK_BIND", "/v1/models", MOCK_REJECT_STREAM_OPTIONS="0")
        legacy = launch(stack, folder, args.mock.resolve(), "MOCK_BIND", "/v1/models", MOCK_REJECT_STREAM_OPTIONS="1")
        password = secrets.token_urlsafe(24)
        api = launch(stack, folder, args.dashboard.resolve(), "BIND", "/api/health", APP_PASSWORD=password,
                     CLOUD_SHELL="false", LLM_CLOUDSHELL_PROJECT="",
                     DATA_DIR=str(folder / "db"), SECRET_KEY=secrets.token_hex(32), COOKIE_SECURE="0", TRUST_PROXY="0",
                     GOOGLE_OAUTH_CLIENT_ID="", GOOGLE_OAUTH_CLIENT_SECRET="", GOOGLE_OAUTH_REDIRECT_URI="",
                     HF_TOKEN="", OPENAI_API_KEY="", OLLAMA_BASE_URL="", VLLM_BASE_URL="", GCP_FAKE="1", GCP_ENABLE_POWER="1")
        check_api(api, mock, legacy, password)
    print("Passed API integration smoke test")


if __name__ == "__main__":
    main()
