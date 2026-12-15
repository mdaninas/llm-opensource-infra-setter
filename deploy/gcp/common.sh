#!/usr/bin/env bash
# Variabel yang dipakai skrip gcloud di mesin operator.
: "${GCP_PROJECT:?Isi GCP_PROJECT dengan project ID}"
GCP_ZONE=${GCP_ZONE:-asia-southeast2-a}
GCP_INSTANCE=${GCP_INSTANCE:-llm-dashboard-vm}
GCP_REGION=${GCP_ZONE%-*}
POWER_ROLE="projects/$GCP_PROJECT/roles/vmPowerOperator"

gc() { gcloud "$@" --project="$GCP_PROJECT"; }

ensure_account() {
    local name=$1 email="$1@$GCP_PROJECT.iam.gserviceaccount.com"
    if ! gc iam service-accounts describe "$email" >/dev/null 2>&1; then
        gc iam service-accounts create "$name" --display-name="$name"
    fi
}

grant_power() {
    gc compute instances add-iam-policy-binding "$GCP_INSTANCE" --zone="$GCP_ZONE" \
        --member="serviceAccount:$1" --role="$POWER_ROLE" >/dev/null
}
