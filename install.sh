#!/usr/bin/env bash
# Standalone bootstrap distributed alongside the Linux amd64 release.
set -euo pipefail

fail() { printf 'Error: %s\n' "$*" >&2; exit 1; }

if [[ ${1:-} == --help || ${1:-} == -h ]]; then
    echo "Usage: bash install.sh [--local | dashboard.example.org]"
    echo "First install defaults to private SSH access. Updates reuse ~/llm-dashboard/.env."
    exit 0
fi
(( $# <= 1 )) || fail "Pass a single domain or --local."
[[ $(uname -s) == Linux && $(uname -m) == x86_64 ]] ||
    fail "The VM package requires Linux x86_64 (amd64)."
[[ -n ${HOME:-} && -d $HOME && -w $HOME ]] || fail "A writable home directory is required."

base=https://github.com/mdaninas/llm-opensource-infra-setter/releases/latest/download
pkg=llm-dashboard-linux-amd64.tar.gz
dest="$HOME/llm-dashboard"
files=(init.sh .env.example Caddyfile docker-compose.yml deploy/gcp/setup-vm.sh images.tar)

# Keep downloads separate from the running installation, on the same filesystem.
stage=$(mktemp -d "$HOME/.llm-dashboard.XXXXXXXX")
cleanup() {
    if [[ $stage == "$HOME"/.llm-dashboard.???????? && ! -L $stage ]]; then
        rm -rf -- "$stage"
    fi
}
trap cleanup EXIT
if command -v flock >/dev/null; then
    exec 9>>"$HOME/.llm-dashboard-install.lock"
    flock -n 9 || fail "Another dashboard installer is running."
fi

for path in "$dest" "$dest/deploy" "$dest/deploy/gcp" "$dest/.env"; do
    [[ ! -L $path ]] || fail "Refusing to install through a symlink at $path."
done
[[ ! -e $dest/.git && ! -e $dest/Dockerfile ]] ||
    fail "$dest contains source code. Move the checkout before installing a VM package."
if [[ -d $dest && ! -f $dest/images.tar && -n $(ls -A -- "$dest") ]]; then
    fail "$dest is not an existing VM package. Move it before installing."
fi

echo "Downloading the dashboard package and checksum..."
for name in "$pkg.sha256" "$pkg"; do
    curl -q -fsSL --proto '=https' --retry 3 --connect-timeout 15 \
        -o "$stage/$name" "$base/$name"
done
checksum=$(<"$stage/$pkg.sha256")
digest=${checksum%% *}
[[ $digest =~ ^[a-fA-F0-9]{64}$ && $checksum == "$digest  $pkg" ]] ||
    fail "Invalid release checksum file."
(cd "$stage" && sha256sum -c "$pkg.sha256") ||
    fail "Package verification failed. Retry the download before installing."

echo "Extracting the verified package..."
tar --no-same-owner -xzf "$stage/$pkg" -C "$stage"
src="$stage/llm-dashboard"
for path in "$src" "$src/deploy" "$src/deploy/gcp"; do
    [[ -d $path && ! -L $path ]] || fail "Unexpected package layout."
done
for name in "${files[@]}"; do
    [[ -f $src/$name && ! -L $src/$name && -s $src/$name ]] ||
        fail "Invalid or missing package file: $name"
    [[ ! -d $dest/$name ]] || fail "Cannot replace directory $dest/$name."
done

# Only replace the files shipped by the package. User configuration stays in place.
mkdir -p -- "$dest/deploy/gcp"
for name in "${files[@]}"; do
    mv -fT -- "$src/$name" "$dest/$name"
done
cd "$dest"
if (( $# == 0 )) && [[ ! -e .env ]]; then
    set -- --local
fi
bash init.sh "$@"
