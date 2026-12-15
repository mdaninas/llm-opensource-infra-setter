#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
mode=${1:-remote}
case "$mode" in
    remote|gpu) ;;
    cpu) echo "Profil Ollama lokal sudah dihapus. Gunakan mode remote lalu buat model di Server & VM." >&2; exit 2 ;;
    *) echo "Pemakaian: bash setup-vm.sh remote|gpu" >&2; exit 2 ;;
esac
if [[ ! -f .env ]]; then
    echo "Jalankan bash init.sh untuk menyiapkan dashboard beserta .env." >&2
    exit 1
fi
if [[ -f images.tar ]]; then
    [[ $mode == remote ]] || { echo "Paket VM hanya untuk dashboard dengan inferensi eksternal." >&2; exit 1; }
    [[ $(uname -m) == x86_64 ]] || { echo "Paket ini memerlukan VM Linux x86_64 (amd64)." >&2; exit 1; }
elif [[ ! -f Dockerfile ]]; then
    echo "Paket tidak lengkap. Ekstrak ulang arsip beserta images.tar." >&2
    exit 1
fi
root=()
if [[ $(id -u) != 0 ]]; then
    sudo -v
    root=(sudo)
fi
docker_cmd=("${root[@]}" docker)

if ! command -v docker >/dev/null || ! "${docker_cmd[@]}" compose version >/dev/null 2>&1; then
    source /etc/os-release
    case "$ID" in debian|ubuntu) ;; *) echo "Instal Docker Engine dan Compose untuk $ID, lalu jalankan ulang." >&2; exit 1 ;; esac
    "${root[@]}" apt-get update
    "${root[@]}" apt-get install -y ca-certificates curl
    "${root[@]}" install -m 0755 -d /etc/apt/keyrings
    "${root[@]}" curl -fsSL "https://download.docker.com/linux/$ID/gpg" -o /etc/apt/keyrings/docker.asc
    "${root[@]}" chmod a+r /etc/apt/keyrings/docker.asc
    printf 'deb [arch=%s signed-by=/etc/apt/keyrings/docker.asc] https://download.docker.com/linux/%s %s stable\n' \
        "$(dpkg --print-architecture)" "$ID" "$VERSION_CODENAME" | "${root[@]}" tee /etc/apt/sources.list.d/docker.list >/dev/null
    "${root[@]}" apt-get update
    "${root[@]}" apt-get install -y docker-ce docker-ce-cli containerd.io docker-buildx-plugin docker-compose-plugin
elif ! command -v curl >/dev/null; then
    "${root[@]}" apt-get update
    "${root[@]}" apt-get install -y ca-certificates curl
fi
"${root[@]}" systemctl enable --now docker
# Ekstraksi paket dapat mengganti Caddyfile. Label yang berubah
# meminta Compose membuat ulang proxy agar membaca berkas yang baru.
caddy_hash=$(sha256sum Caddyfile | cut -d' ' -f1)
compose=("${root[@]}" env "CADDYFILE_HASH=$caddy_hash" docker compose --env-file .env -f docker-compose.yml)
if [[ $mode == gpu ]]; then
    if ! nvidia-smi -L; then
        echo "Tunggu pemasangan driver GPU pada VM, lalu cek nvidia-smi -L." >&2
        exit 1
    fi
    if ! command -v nvidia-ctk >/dev/null; then
        "${root[@]}" apt-get update
        "${root[@]}" apt-get install -y curl gnupg
        curl -fsSL https://nvidia.github.io/libnvidia-container/gpgkey | \
            "${root[@]}" gpg --dearmor --yes --batch -o /usr/share/keyrings/nvidia-container-toolkit-keyring.gpg
        curl -fsSL https://nvidia.github.io/libnvidia-container/stable/deb/nvidia-container-toolkit.list | \
            sed 's#deb https://#deb [signed-by=/usr/share/keyrings/nvidia-container-toolkit-keyring.gpg] https://#' | \
            "${root[@]}" tee /etc/apt/sources.list.d/nvidia-container-toolkit.list >/dev/null
        "${root[@]}" apt-get update
        "${root[@]}" apt-get install -y nvidia-container-toolkit
    fi
    if ! "${docker_cmd[@]}" info --format '{{json .Runtimes}}' | grep -q '"nvidia"'; then
        "${root[@]}" nvidia-ctk runtime configure --runtime=docker
        "${root[@]}" systemctl restart docker
    fi
    compose+=(-f docker-compose.gpu.yml)
fi
"${compose[@]}" config --quiet
if [[ -f images.tar ]]; then
    echo "Memuat image dashboard dan Caddy dari paket VM..."
    "${docker_cmd[@]}" image load --input images.tar
    "${compose[@]}" up -d --no-build --pull never
else
    "${compose[@]}" up -d --build
fi
"${compose[@]}" ps
