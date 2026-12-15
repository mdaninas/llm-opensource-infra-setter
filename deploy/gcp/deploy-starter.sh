#!/usr/bin/env bash
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
source "$here/common.sh"
: "${DASHBOARD_URL:?Isi DASHBOARD_URL dengan origin HTTPS dashboard}"
if ! [[ $DASHBOARD_URL =~ ^https://[a-zA-Z0-9.-]+(:[0-9]+)?/?$ ]]; then
    echo "DASHBOARD_URL harus berupa origin HTTPS, misalnya https://llm.example.org." >&2
    exit 2
fi
service=${STARTER_SERVICE:-llm-dashboard-starter}
region=${STARTER_REGION:-$GCP_REGION}
secret=${STARTER_SECRET:-llm-dashboard-starter-password}
account=${STARTER_ACCOUNT:-llm-dashboard-starter}
email="$account@$GCP_PROJECT.iam.gserviceaccount.com"
gc services enable run.googleapis.com cloudbuild.googleapis.com artifactregistry.googleapis.com secretmanager.googleapis.com
ensure_account "$account"
grant_power "$email"
if ! gc secrets describe "$secret" >/dev/null 2>&1; then
    gc secrets create "$secret" --replication-policy=automatic
fi
version=$(gc secrets versions list "$secret" --filter='state:ENABLED' --sort-by='~createTime' --limit=1 --format='value(name)')
if [[ -z $version ]]; then
    read -rsp 'Masukkan kata sandi Starter baru: ' password
    echo >&2
    [[ -n $password ]] || { echo "Kata sandi wajib diisi." >&2; exit 1; }
    printf '%s' "$password" | gc secrets versions add "$secret" --data-file=- >/dev/null
    unset password
    version=$(gc secrets versions describe latest --secret="$secret" --format='value(name)')
fi
gc secrets add-iam-policy-binding "$secret" --member="serviceAccount:$email" --role=roles/secretmanager.secretAccessor >/dev/null
gc run deploy "$service" --region="$region" --source="$here/../../starter" --service-account="$email" \
    --allow-unauthenticated --min-instances=0 --max-instances=2 \
    --set-secrets="STARTER_PASSWORD=$secret:${version##*/}" \
    --set-env-vars="GCP_PROJECT=$GCP_PROJECT,GCP_ZONE=$GCP_ZONE,GCP_INSTANCE=$GCP_INSTANCE,DASHBOARD_URL=$DASHBOARD_URL"
url=$(gc run services describe "$service" --region="$region" --format='value(status.url)')
printf 'Isi STARTER_URL=%s pada .env dashboard dan terapkan kembali Docker Compose.\n' "$url"
