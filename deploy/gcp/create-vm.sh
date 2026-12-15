#!/usr/bin/env bash
set -euo pipefail
source "$(dirname "$0")/common.sh"

mode=${1:-cpu}
network=${GCP_NETWORK:-default}
subnet=${GCP_SUBNET:-$network}
address_name=${GCP_ADDRESS_NAME:-$GCP_INSTANCE-ip}
tag=${GCP_WEB_TAG:-$GCP_INSTANCE-web}
account=${GCP_VM_ACCOUNT:-llm-dashboard-vm}
email="$account@$GCP_PROJECT.iam.gserviceaccount.com"
compute_args=()
case "$mode" in
    cpu) machine=e2-standard-4; image_project=debian-cloud; family=debian-12; disk=50GB ;;
    t4|l4)
        image_project=deeplearning-platform-release
        family=${GCP_GPU_IMAGE_FAMILY:?Pilih keluarga image GPU aktif (lihat README)}
        disk=150GB
        compute_args+=(--maintenance-policy=TERMINATE --metadata=install-nvidia-driver=True)
        if [[ $mode == t4 ]]; then
            machine=n1-standard-8
            compute_args+=(--accelerator=type=nvidia-tesla-t4,count=1)
        else
            machine=g2-standard-8
        fi ;;
    *) echo "Pemakaian: bash create-vm.sh cpu|t4|l4" >&2; exit 2 ;;
esac

gc services enable compute.googleapis.com iam.googleapis.com
ensure_account "$account"
if ! gc iam roles describe vmPowerOperator >/dev/null 2>&1; then
    gc iam roles create vmPowerOperator --title="VM Power Operator" --stage=GA \
        --permissions=compute.instances.get,compute.instances.start,compute.instances.stop
fi
if ! gc compute addresses describe "$address_name" --region="$GCP_REGION" >/dev/null 2>&1; then
    gc compute addresses create "$address_name" --region="$GCP_REGION"
fi
ip=$(gc compute addresses describe "$address_name" --region="$GCP_REGION" --format='value(address)')
if ! gc compute instances describe "$GCP_INSTANCE" --zone="$GCP_ZONE" >/dev/null 2>&1; then
    gc compute instances create "$GCP_INSTANCE" --zone="$GCP_ZONE" \
        --machine-type="${GCP_MACHINE_TYPE:-$machine}" --image-project="$image_project" --image-family="$family" \
        --boot-disk-size="${GCP_DISK_SIZE:-$disk}" --boot-disk-type=pd-balanced \
        --network="$network" --subnet="$subnet" --address="$ip" --tags="$tag" \
        --service-account="$email" --scopes=cloud-platform "${compute_args[@]}"
else
    existing_sa=$(gc compute instances describe "$GCP_INSTANCE" --zone="$GCP_ZONE" --format='value(serviceAccounts[0].email)')
    existing_ip=$(gc compute instances describe "$GCP_INSTANCE" --zone="$GCP_ZONE" --format='value(networkInterfaces[0].accessConfigs[0].natIP)')
    existing_machine=$(gc compute instances describe "$GCP_INSTANCE" --zone="$GCP_ZONE" --format='value(machineType.basename())')
    if [[ $existing_sa != "$email" || $existing_ip != "$ip" || $existing_machine != "${GCP_MACHINE_TYPE:-$machine}" ]]; then
        echo "Konfigurasi VM yang sudah ada berbeda dari profil, IP, atau service account yang dipilih. Periksa nama target." >&2
        exit 1
    fi
fi
grant_power "$email"
if ! gc compute firewall-rules describe "$tag" >/dev/null 2>&1; then
    gc compute firewall-rules create "$tag" --network="$network" --direction=INGRESS \
        --allow=tcp:80,tcp:443 --target-tags="$tag" --source-ranges=0.0.0.0/0
fi
printf 'VM %s · %s\nArahkan DNS A domain dashboard ke %s.\n' "$GCP_INSTANCE" "$GCP_ZONE" "$ip"
