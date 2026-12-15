#!/usr/bin/env bash
# Jalankan dari paket rilis atau direktori source di VM.
set -euo pipefail
cd "$(dirname "$0")"

usage() {
    echo "Pemakaian: bash init.sh [domain.example.com | --local]"
    echo "Tanpa argumen, gunakan .env yang ada atau pilih akses saat pemasangan pertama."
}

fail() { echo "$*" >&2; exit 1; }

valid_domain() {
    local LC_ALL=C label='[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?'
    [[ ${#1} -le 253 && $1 =~ ^($label\.)+[a-z]([a-z0-9-]{0,61}[a-z0-9])?$ ]]
}

if (( $# > 1 )); then usage >&2; exit 2; fi
case ${1:-} in
    -h|--help) usage; exit 0 ;;
    --local|'') ;;
    -*) usage >&2; exit 2 ;;
esac

[[ ! -L .env ]] || fail "Gunakan berkas .env biasa, bukan symlink."
requested=${1:-}
if [[ ! -e .env && -z $requested && -t 0 ]]; then
    read -r -p 'Domain dashboard tanpa https:// (Enter untuk akses privat via SSH): ' requested
fi
if [[ $requested == --local || -z $requested ]]; then
    site=http://localhost
    bind=127.0.0.1
    secure=false
else
    site=${requested,,}
    valid_domain "$site" || fail "Masukkan domain tanpa protokol, port, atau path. Untuk akses privat gunakan --local."
    bind=0.0.0.0
    secure=true
fi

if [[ ! -e .env ]]; then
    # Tulis atomik tanpa menimpa konfigurasi yang dibuat proses lain.
    (
        umask 077
        tmp=$(mktemp .env.init.XXXXXXXX)
        trap 'rm -f -- "$tmp"' EXIT
        password=$(od -An -N24 -tx1 /dev/urandom | tr -d '[:space:]')
        [[ $password =~ ^[0-9a-f]{48}$ ]] || fail "Gagal membuat kata sandi acak."
        while IFS= read -r line || [[ -n $line ]]; do
            case $line in
                APP_PASSWORD=*) echo "APP_PASSWORD=$password" ;;
                CADDY_SITE=*) echo "CADDY_SITE=$site" ;;
                CADDY_BIND=*) echo "CADDY_BIND=$bind" ;;
                COOKIE_SECURE=*) echo "COOKIE_SECURE=$secure" ;;
                *) printf '%s\n' "$line" ;;
            esac
        done < .env.example > "$tmp"
        ln -T -- "$tmp" .env
    )
    echo "Konfigurasi baru disimpan di .env. Kata sandi tidak dicetak ke log."
else
    [[ -f .env && -r .env ]] || fail "Berkas .env tidak bisa dibaca."
    chmod 600 .env
    echo "Memakai kembali .env dan volume data dashboard."
fi

# Baca hanya pengaturan akses. Jangan menjalankan .env sebagai skrip shell.
setting() {
    awk -F= -v key="$1" '
        $1 == key { value=substr($0,length(key)+2) }
        END { gsub(/^[[:space:]\047"]+|[[:space:]\047"]+$/, "", value); print value }
    ' .env
}
[[ -n $(setting APP_PASSWORD) ]] || fail "Isi APP_PASSWORD di .env. Konfigurasi lama tidak ditimpa."
configured=$(setting CADDY_SITE)
configured=${configured:-http://localhost}
if [[ -n $requested && $site != "$configured" ]]; then
    fail "Alamat berbeda dengan .env. Jalankan bash init.sh tanpa argumen atau ubah pengaturan akses di .env terlebih dahulu."
fi
bind=$(setting CADDY_BIND)
secure=$(setting COOKIE_SECURE)
if [[ $configured == http://localhost ]]; then
    [[ ${bind:-127.0.0.1} == 127.0.0.1 && $secure == false ]] ||
        fail "Untuk akses privat, atur CADDY_BIND=127.0.0.1 dan COOKIE_SECURE=false di .env."
    url=http://localhost
    endpoint=localhost:80
else
    valid_domain "$configured" || fail "Periksa CADDY_SITE di .env. Gunakan nama domain tanpa protokol atau http://localhost."
    [[ $bind == 0.0.0.0 && ${secure:-true} == true ]] ||
        fail "Untuk HTTPS publik, atur CADDY_BIND=0.0.0.0 dan COOKIE_SECURE=true di .env."
    url="https://$configured"
    endpoint="$configured:443"
fi

# Pastikan Compose memakai nilai yang diperiksa, meskipun shell berisi variabel lama.
unset APP_PASSWORD CADDY_BIND CADDY_SITE COOKIE_SECURE
bash deploy/gcp/setup-vm.sh remote

# Uji seluruh jalur melalui Caddy di VM, termasuk sertifikat untuk domain publik.
echo "Menunggu dashboard di $url ..."
for attempt in {1..30}; do
    if curl --noproxy '*' --resolve "$endpoint:127.0.0.1" --max-time 4 -fs "$url/api/health" |
        grep -q '"ok":true'; then
        if [[ $configured == http://localhost ]]; then
            echo "Dashboard siap di VM. Dari komputer Anda, buka tunnel SSH di terminal terpisah."
            echo "ssh -N -L 18080:127.0.0.1:80 -o ExitOnForwardFailure=yes USER@IP_VM"
            url=http://localhost:18080
        fi
        echo "Buka $url/#instances"
        printf "Untuk melihat kata sandi di terminal pribadi, jalankan grep '^APP_PASSWORD=' %q\n" "$PWD/.env"
        exit 0
    fi
    sleep 2
done
printf 'Dashboard belum merespons. Cek log dengan cd %q && sudo docker compose logs --tail=50 app caddy\n' "$PWD" >&2
if [[ $configured != http://localhost ]]; then
    echo "Periksa DNS domain ke IP VM, firewall TCP 80/443, dan penerbitan sertifikat Caddy." >&2
fi
exit 1
