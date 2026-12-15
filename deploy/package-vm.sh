#!/usr/bin/env bash
# Buat paket mandiri dari image Linux amd64 yang sudah dibangun di runner.
set -euo pipefail
cd "$(dirname "$0")/.."
image=${1:?Berikan nama image beserta tag sha-COMMIT}
[[ $image =~ ^ghcr.io/[a-z0-9_.-]+/[a-z0-9_.-]+:sha-[0-9a-f]{40}$ ]] ||
    { echo "Nama atau tag image tidak valid." >&2; exit 2; }

out=target/llm-dashboard-linux-amd64.tar.gz
mkdir -p target
stage=$(mktemp -d target/package.XXXXXXXX)
trap 'rm -rf -- "$stage"' EXIT
dir="$stage/llm-dashboard"
mkdir -p "$dir/deploy/gcp"
cp .env.example init.sh Caddyfile "$dir/"
cp deploy/gcp/setup-vm.sh "$dir/deploy/gcp/"
chmod +x "$dir/init.sh" "$dir/deploy/gcp/setup-vm.sh"

# Gunakan tag terpisah supaya docker load tidak mengubah tag Caddy milik aplikasi lain.
proxy="llm-dashboard-caddy:${image##*:}"
docker image tag caddy:2-alpine "$proxy"
for ref in "$image" "$proxy"; do
    [[ $(docker image inspect --format '{{.Os}}/{{.Architecture}}' "$ref") == linux/amd64 ]] ||
        { echo "Image $ref harus linux/amd64." >&2; exit 1; }
done
sed -e "s|^    build: \\.$|    image: $image|" \
    -e "s|^    image: caddy:2-alpine$|    image: $proxy|" \
    docker-compose.yml > "$dir/docker-compose.yml"
images=$(APP_PASSWORD=verify docker compose --env-file "$dir/.env.example" -f "$dir/docker-compose.yml" config --images)
[[ $(printf '%s\n' "$images" | sort) == "$(printf '%s\n' "$image" "$proxy" | sort)" ]] ||
    { echo "Daftar image di paket tidak cocok." >&2; exit 1; }
docker image save --output "$dir/images.tar" "$image" "$proxy"
tar -C "$stage" -czf "$out" llm-dashboard
(cd target && sha256sum "${out##*/}" > "${out##*/}.sha256")
echo "Paket siap di $out"
