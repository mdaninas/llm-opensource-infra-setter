#!/usr/bin/env bash
set -euo pipefail
source "$(dirname "$0")/common.sh"
case "${1:-}" in
    status) gc compute instances describe "$GCP_INSTANCE" --zone="$GCP_ZONE" --format='value(status)' ;;
    start|stop) gc compute instances "$1" "$GCP_INSTANCE" --zone="$GCP_ZONE" ;;
    *) echo "Pemakaian: bash vm-power.sh status|start|stop" >&2; exit 2 ;;
esac
