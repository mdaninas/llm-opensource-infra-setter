#!/bin/bash
set -Eeuo pipefail
umask 022
model='@MODEL@'
image='@IMAGE@'
stage=installing

report() {
  curl -fsS --max-time 5 --retry 2 -H 'Metadata-Flavor: Google' -X PUT --data "$1" \
    http://metadata.google.internal/computeMetadata/v1/instance/guest-attributes/llmd/stage >/dev/null
}
trap 'report "failed-$stage"' ERR
report "$stage"
if ! command -v docker >/dev/null || ! command -v nginx >/dev/null; then
  export DEBIAN_FRONTEND=noninteractive
  apt-get -o Acquire::Retries=3 update
  apt-get -o DPkg::Lock::Timeout=180 install -y --no-install-recommends docker.io nginx-light ca-certificates
fi
systemctl enable --now docker
umask 077
# The model manager is loopback only. IAP clients can access inference and discovery.
cat >/etc/nginx/sites-available/llmd <<'CONF'
server {
    listen 11435;
    allow 35.235.240.0/20;
    deny all;
    location ~ ^/v1/(models|chat/completions)$ {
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
if ! docker container inspect llmd >/dev/null 2>&1; then
  docker run -d --name llmd --restart unless-stopped --network host \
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
  timeout 1800 docker exec llmd ollama pull "$model"
fi
stage=starting
report "$stage"
# Warm the weights before publishing the provider.
curl -fsS --max-time 300 -H 'Content-Type: application/json' \
  -d "{\"model\":\"$model\",\"stream\":false,\"keep_alive\":\"10m\"}" \
  http://127.0.0.1:11434/api/generate >/dev/null
report ready
