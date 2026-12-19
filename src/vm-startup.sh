#!/bin/bash
set -Eeuo pipefail
umask 022
model='@MODEL@'
projector='@PROJECTOR@'
image='@IMAGE@'
gpu='@GPU@'
revision='@REVISION@'
gated='@GATED@'
task='@TASK@'
# Official linux/amd64 vllm/vllm-openai:v0.35.0
vllm='docker.io/vllm/vllm-openai@sha256:2bc6605febd23ee04e059289f098f85346c403fb43c674df16279ed1aeb7d9ff'
stage=installing

report() {
  curl -fsS --max-time 5 --retry 2 -H 'Metadata-Flavor: Google' -X PUT --data "$1" \
    http://metadata.google.internal/computeMetadata/v1/instance/guest-attributes/llmd/stage >/dev/null
}
trap 'report "failed-$stage"' ERR
report "$stage"
export DEBIAN_FRONTEND=noninteractive
export NEEDRESTART_MODE=a
if [[ "$gpu" == yes ]]; then
  stage=drivers
  report "$stage"
  if ! nvidia-smi -L >/dev/null 2>&1; then
    apt-get -o Acquire::Retries=3 update
    apt-get -o DPkg::Lock::Timeout=300 install -y --no-install-recommends \
      "linux-headers-$(uname -r)" nvidia-headless-580-server nvidia-utils-580-server
    if ! modprobe nvidia || ! nvidia-smi -L; then
      # A first boot with nouveau loaded can require a single driver reboot.
      if [[ ! -e /var/lib/llmd-driver-reboot ]]; then
        touch /var/lib/llmd-driver-reboot
        systemctl reboot
        exit 0
      fi
      false
    fi
  fi
  nvidia-smi --query-gpu=name --format=csv,noheader | grep -E 'T4|L4|A100'
  stage=installing
  report "$stage"
fi
if ! command -v docker >/dev/null || ! command -v nginx >/dev/null; then
  apt-get -o Acquire::Retries=3 update
  apt-get -o DPkg::Lock::Timeout=180 install -y --no-install-recommends docker.io nginx-light ca-certificates
fi
systemctl enable --now docker
device=()
if [[ "$gpu" == yes ]]; then
  if ! command -v nvidia-ctk >/dev/null; then
    apt-get -o DPkg::Lock::Timeout=180 install -y --no-install-recommends gnupg
    curl -fsSL --retry 3 https://nvidia.github.io/libnvidia-container/gpgkey |
      gpg --batch --yes --dearmor -o /usr/share/keyrings/nvidia-container-toolkit.gpg
    echo 'deb [signed-by=/usr/share/keyrings/nvidia-container-toolkit.gpg] https://nvidia.github.io/libnvidia-container/stable/deb/amd64 /' > /etc/apt/sources.list.d/nvidia-container-toolkit.list
    apt-get -o Acquire::Retries=3 update
    apt-get -o DPkg::Lock::Timeout=180 install -y nvidia-container-toolkit
  fi
  nvidia-ctk runtime configure --runtime=docker
  systemctl restart docker
  device=(--gpus all)
fi
umask 077
# The model manager is loopback only. IAP clients can access inference and discovery.
cat >/etc/nginx/sites-available/llmd <<'CONF'
server {
    listen 11435;
    allow 35.235.240.0/20;
    deny all;
    location = /v1/hub-files {
        if (!-f /run/llmd-hub-ready) { return 404; }
        if ($http_authorization != "Bearer @KEY@") { return 403; }
        if ($request_method != POST) { return 405; }
        client_max_body_size 48m;
        proxy_request_buffering off;
        proxy_http_version 1.1;
        proxy_pass http://127.0.0.1:11436;
    }
    location ~ ^/v1/(models|chat/completions|audio/transcriptions)$ {
        if ($http_authorization != "Bearer @KEY@") { return 403; }
        proxy_set_header Authorization "";
        proxy_set_header Host localhost;
        proxy_http_version 1.1;
        proxy_buffering off;
        proxy_read_timeout 600s;
        client_max_body_size 32m;
        proxy_pass http://127.0.0.1:11434;
    }
    location / { return 404; }
}
CONF
unlink /etc/nginx/sites-enabled/default 2>/dev/null || true
ln -sf /etc/nginx/sites-available/llmd /etc/nginx/sites-enabled/llmd
nginx -t
systemctl enable --now nginx
systemctl reload nginx
weights=llmd-weights
mount=()
if [[ "$gated" == yes ]]; then
  weights=/var/lib/llmd-weights
  mount=(-v "$weights:/weights:ro")
  if [[ ! -f "$weights/.complete" ]]; then
    stage=authorizing
    result=0
    timeout 2700 python3 - <<'RECEIVE' || result=$?
@RECEIVER@
RECEIVE
    unlink /run/llmd-hub-ready 2>/dev/null || true
    if [[ "$result" != 0 ]]; then
      if [[ "$result" != 2 ]]; then stage=downloading; fi
      false
    fi
    touch "$weights/.complete"
  fi
fi
if [[ -n "$projector" ]]; then
  # Use the exact same Hub revision for both components, including after a restart.
  weights=/var/lib/llmd-weights
  repo=${model#hf.co/}
  repo=${repo%:*}
  file=${model##*:}
  stage=downloading
  report "$stage"
  if [[ "$gated" != yes ]]; then
    mkdir -p "$weights"
    for name in "$file" "$projector"; do
      if [[ ! -s "$weights/$name" ]]; then
        curl -fsSL --proto '=https' --retry 3 --max-time 1800 \
          "https://huggingface.co/$repo/resolve/$revision/$name" -o "$weights/.partial"
        mv "$weights/.partial" "$weights/$name"
      fi
    done
  fi
  # Official ggml-org/llama.cpp b13449, Linux amd64 server and server-cuda.
  server=ghcr.io/ggml-org/llama.cpp@sha256:cfef440273086f0ee90eb12760ec5759036e43e8e34288ad7479e94f13127ca6
  offload=(-ngl 0 --no-mmproj-offload)
  if [[ "$gpu" == yes ]]; then
    server=ghcr.io/ggml-org/llama.cpp@sha256:f83e5a430fc944dd42be13c20f8e9789e99e701e977abbf90da45d68da7d6e32
    offload=(-ngl 999)
  fi
  if ! docker container inspect llmd >/dev/null 2>&1; then
    docker run -d --name llmd --restart unless-stopped --network host "${device[@]}" \
      --health-cmd='curl -fsS http://127.0.0.1:11434/health' \
      -v "$weights:/weights:ro" \
      "$server" -m "/weights/$file" --mmproj "/weights/$projector" "${offload[@]}" \
      --alias "$model" --host 127.0.0.1 --port 11434 --jinja --parallel 1 --ctx-size 4096 --no-webui --offline
  else
    docker start llmd
  fi
  stage=starting
  report "$stage"
  for i in {1..120}; do
    if curl -fsS --max-time 5 http://127.0.0.1:11434/health >/dev/null; then
      stage=vision
      python3 - "$model" <<'VISION'
@VISION_PROBE@
VISION
      report ready
      exit 0
    fi
    sleep 5
  done
  false
fi
if [[ "$model" != hf.co/* ]]; then
  # Only pinned Safetensors. The inference container runs offline and
  # never opts into a repository's custom Python code.
  stage=downloading
  report "$stage"
  if ! docker container inspect llmd >/dev/null 2>&1; then
    if [[ "$gated" != yes ]]; then
      timeout 1800 docker run --rm -v llmd-weights:/weights --entrypoint python3 "$vllm" \
      -c 'from huggingface_hub import snapshot_download
import sys
snapshot_download(repo_id=sys.argv[1], revision=sys.argv[2], local_dir="/weights",
    allow_patterns=["model*.safetensors", "*.json", "*.model", "*.tiktoken", "*.txt", "*.jinja"],
    ignore_patterns=["*/*"])' "$model" "$revision"
    fi
    args=(/weights --served-model-name "$model" --host 127.0.0.1 --port 11434
      --load-format safetensors --max-num-seqs 1 --enforce-eager)
    extra=()
    case "$task" in
      speech) ;; # Whisper sets its own decoder context.
      vision) args+=(--max-model-len 4096) ;;
      classification|image-classification|embedding|seq2seq)
        cat >/var/lib/llmd-transformers.py <<'ADAPTER'
@TRANSFORMERS@
ADAPTER
        extra=(--entrypoint python3 -v /var/lib/llmd-transformers.py:/serve.py:ro)
        args=(/serve.py "$model" "$task") ;;
      *) args+=(--max-model-len 2048) ;;
    esac
    docker run -d --name llmd --restart unless-stopped --network host --shm-size=2g --gpus all \
      -v "$weights:/weights:ro" -e HF_HUB_OFFLINE=1 -e VLLM_NO_USAGE_STATS=1 \
      "${extra[@]}" "$vllm" "${args[@]}"
  else
    docker start llmd
  fi
  stage=starting
  report "$stage"
  for i in {1..120}; do
    if curl -fsS --max-time 5 http://127.0.0.1:11434/health >/dev/null; then
      report ready
      exit 0
    fi
    sleep 5
  done
  false
fi
if ! docker container inspect llmd >/dev/null 2>&1; then
  docker run -d --name llmd --restart unless-stopped --network host "${device[@]}" "${mount[@]}" \
    -v llmd-models:/root/.ollama -e OLLAMA_HOST=127.0.0.1:11434 \
    -e OLLAMA_CONTEXT_LENGTH=2048 -e OLLAMA_NUM_PARALLEL=1 -e OLLAMA_NO_CLOUD=1 "$image"
else
  docker start llmd
fi
for i in {1..60}; do
  curl -fsS http://127.0.0.1:11434/api/version >/dev/null && break
  sleep 2
done
stage=downloading
report "$stage"
if ! docker exec llmd ollama show "$model" >/dev/null 2>&1; then
  if [[ "$gated" == yes ]]; then
    printf 'FROM /weights/%s\n' "${model##*:}" > "$weights/Modelfile"
    timeout 1800 docker exec llmd ollama create "$model" -f /weights/Modelfile
  else
    timeout 1800 docker exec llmd ollama pull "$model"
  fi
fi
stage=starting
report "$stage"
# Warm the weights before publishing the provider.
curl -fsS --max-time 300 -H 'Content-Type: application/json' \
  -d "{\"model\":\"$model\",\"stream\":false,\"keep_alive\":\"10m\"}" \
  http://127.0.0.1:11434/api/generate >/dev/null
if [[ "$gpu" == yes ]]; then
  curl -fsS http://127.0.0.1:11434/api/ps |
    python3 -c 'import json,sys; sys.exit(0 if any(m.get("size_vram",0)>0 for m in json.load(sys.stdin)["models"]) else 1)'
fi
report ready
