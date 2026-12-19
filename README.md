# LLM Test Dashboard

Deploy a language model on Google Cloud, connect a provider, and chat from your browser. The dashboard saves conversations in SQLite.

Run the dashboard directly in Google Cloud Shell for interactive use or on a CPU-only VM for longer sessions. Connect it to a hosted provider such as Hugging Face or a private Cloud Run service for inference.

| Where are you starting? | Start here |
| --- | --- |
| Google Cloud Shell | [Run the dashboard in your current session](#google-cloud-quickstart) |
| Planning an inference host | [Check existing VMs and estimate model requirements](#plan-infrastructure) |
| Run a model on a new Compute Engine VM | [Create and manage an inference VM from the dashboard](#deploy-a-model-to-compute-engine) |
| A dedicated Compute Engine host | [Create a VM and connect over SSH](#host-on-compute-engine) |
| An existing Debian or Ubuntu VM | [Install the release package](#install-on-a-vm) |
| A running dashboard | [Try Hugging Face](#try-hugging-face) or [deploy a model to Cloud Run](#deploy-to-cloud-run) |
| A local source checkout | [Run with Docker Compose or Rust](#local-development) |

[Manage a dedicated VM](#reconnect-or-stop-the-vm) · [Update and back up](#update-and-back-up) · [Troubleshoot](#troubleshooting) · [Optional infrastructure](#optional-infrastructure-tools)

## Google Cloud quickstart

Run the dashboard **inside your current [Cloud Shell](https://console.cloud.google.com/cloudshell) session**. This path creates no Compute Engine instances or Cloud Run services. It requires no Docker daemon, nested virtualization, SSH tunnel, or firewall changes.

1. At the `@cloudshell` prompt, install the [launcher](cloudshell.py) from the latest successful release. If you have already installed it, use the update command below.

   ```sh
   curl -fsSL https://github.com/mdaninas/llm-opensource-infra-setter/releases/latest/download/cloudshell.py -o ~/cloudshell.py.new &&
   mv ~/cloudshell.py.new ~/cloudshell.py &&
   python3 ~/cloudshell.py --update
   ```

2. On the first run, choose a unique dashboard password of at least 12 characters. Type it twice. The terminal hides your input.
3. If Cloud Shell asks you to authorize `gcloud`, click **Authorize**. The launcher prints the Google account and project that the dashboard uses.
4. Keep the process running. In the Cloud Shell toolbar, select **Web Preview → Preview on port 8080**. Sign in with the password you chose and click **Masuk**.
5. [Review your VMs](#plan-infrastructure) or use **Cek spek minimum** to size a model. To send a prompt, [connect a provider](#try-hugging-face) or [deploy a model to Cloud Run](#deploy-to-cloud-run). Cloud Run uses your Cloud Shell account automatically, so you don't need to set up Google sign-in.

**Update from GitHub.** Each push to `main` starts the [release workflow](https://github.com/mdaninas/llm-opensource-infra-setter/actions/workflows/package.yml). Once it succeeds, press `Ctrl+C` in the dashboard terminal and run this command. It verifies the latest published package, replaces the cached server with its embedded web interface, and starts it using your existing password and database.

```sh
python3 ~/cloudshell.py --update
```

Reload Web Preview to see the changes. During a build, the previous successful release remains available. To update the launcher itself, repeat step 1.

**Restart without downloading.** In a new Cloud Shell session, run the following command and reopen [Web Preview](https://docs.cloud.google.com/shell/docs/using-web-preview).

```sh
python3 ~/cloudshell.py
```

| Task | Command or location |
| --- | --- |
| Use a different preview port | `python3 ~/cloudshell.py --port 8081`, then select port 8081 in Web Preview |
| Back up the workspace | Stop the process and securely copy `~/.local/share/llm-dashboard/` including the database, secret key, and password file |

The launcher verifies the release archive against its SHA-256 checksum, extracts the Linux x86_64 binary, and binds it to `127.0.0.1`. It disables power controls for the host. The dashboard asks `gcloud` for short-lived tokens of your Cloud Shell account and never stores them. Anyone signed in to the dashboard can deploy and call Cloud Run models with that account. The login password is stored in a private file under your home directory. Anyone with access to that directory can read it.

> [!NOTE]
> Cloud Shell ends idle sessions. The dashboard goes offline when the session ends. Your files persist in a [standard Cloud Shell home directory](https://docs.cloud.google.com/shell/docs/how-cloud-shell-works) across sessions and projects, subject to [storage and inactivity limits](https://docs.cloud.google.com/shell/docs/quotas-limits). Use standard mode to keep your data. Any separately deployed resources keep their own lifecycle and billing.

## Plan infrastructure

### View existing VMs

The dashboard opens on **Daftar VM** (VM list). The inventory table lists Compute Engine instances across zones in the selected project, newest first, including stopped machines. Search by name, zone, or machine type, filter by status, or select a VM name to inspect it in Google Cloud Console. **Segarkan** refreshes the list. The separate **Model di Compute Engine** panel controls only inference VMs created by this dashboard.

- In Cloud Shell, the launcher reads the [project selected in the console](https://docs.cloud.google.com/shell/docs/how-cloud-shell-works) at startup. It uses [gcloud compute instances list](https://docs.cloud.google.com/sdk/gcloud/reference/compute/instances/list) under your authorized Cloud Shell account. Restart the launcher after switching projects. People signed in to this dashboard can see that inventory.
- On other hosts, [connect Google Cloud](#connect-google-cloud) and select or enter a project. The dashboard uses the [Compute Engine aggregated list API](https://docs.cloud.google.com/compute/docs/reference/rest/v1/instances/aggregatedList). Enable the Compute Engine API and grant the selected identity `compute.instances.list`. A connection error and an empty project have separate messages.

### Estimate model requirements

1. Open **Cek spek minimum** (Check minimum specs) from the sidebar or **Daftar VM**. The included [Gemma 4 example](https://huggingface.co/google/gemma-4-26B-A4B-it) works offline.
2. Paste a public Hugging Face model URL or `owner/model` and select **Baca model**. Your browser requests public model metadata and `config.json` directly from Hugging Face without sending dashboard credentials or downloading weights. For private models or unsupported formats, choose **Input manual**.
3. Verify the **total** parameter count in billions. For a mixture of experts, include inactive experts. Adjust weight precision, context per session (prompt plus response), parallel sessions, available VRAM in GiB, and runtime reserve.
4. Compare the estimated VRAM, CPU-only RAM, VM disk, and single-GPU machine suggestion. Select another precision to see whether the model fits. A calculation never provisions infrastructure.

The estimate uses 4, 2, 1.1, or 0.6 bytes per parameter for FP32, FP16/BF16, 8-bit, or 4-bit weights. Quantization overhead varies. The [KV cache](https://huggingface.co/docs/transformers/en/kv_cache) uses 16-bit keys and values and accounts for local and full attention when the configuration describes both. Override the per-token cache size when the engine or architecture differs. The manual 128 KiB default is illustrative.

Allow for runtime overhead (default 15%, at least 1 GiB), 2 GiB extra for the OS on CPU hosts, and 20 GiB of disk beyond one copy of the weights. These are planning assumptions for text inference. Validate the checkpoint format, actual free memory, throughput, and [GPU availability](https://docs.cloud.google.com/compute/docs/regions-zones/gpu-regions-zones) before spending money. The estimator does not change the available Cloud Run presets.

## Deploy a model to Compute Engine

Start the [Cloud Shell dashboard](#google-cloud-quickstart) in standard mode. A running dashboard needs a one-time restart with `python3 ~/cloudshell.py --update` to install a new release. The VM workflow uses the Cloud Shell account and project shown in **Daftar VM**, even when another account is connected for Cloud Run. Anyone who can sign in to this dashboard can create billable VMs and manage these deployments.

1. Open **Daftar VM → Buat VM & deploy model**. Paste a public or gated Hugging Face URL, an `owner/repository` ID or a direct GGUF file link on the main branch. You can also select a quick preset. Without a Cloud Shell login, localhost shows an explicitly labeled offline simulation.
2. **Otomatis** prefers CPUs for GGUF weights up to 3 GiB and GPUs for larger models when a compatible machine is available. Pick **GPU NVIDIA** to require a GPU. Check the region, zone, disk, hourly and monthly estimate. Open **Sesuaikan mesin, zona, dan disk** for overrides. The selected region can change when the model changes.
   - The form requests fresh USD prices when you select a machine or zone. If needed, select **Aktifkan API harga dan kuota** and confirm to enable Cloud Billing API and Compute Engine API for the displayed project. Select **Periksa lagi** to refresh both checks after activation or quota changes.
   - GPU choices show usage, limits and the remaining allocation for the selected GPU type in the region and for all GPUs across the project. Deployment requires one available GPU in both scopes. Change region or machine if regional quota runs out. A global limit applies across regions.
   - When GCP reports zero remaining GPUs in either scope, **Alternatif CPU** automatically looks for a single-file GGUF of the selected chat model on Hugging Face. It reuses an existing GGUF selection. A failed quota check does not trigger a search. For gated models, verify access first.
   - Review the publisher, filename, CPU, memory, disk, zone and hourly estimate. Select **Gunakan GGUF di CPU** to load that plan in the same region and refresh GCP pricing. **Kembali ke pilihan GPU** restores the original selection. Creating a VM still requires cost confirmation. For image chat, look for **Chat multimodal** and the projector filename before deploying. Image processing can be slower on CPU.
   - The search checks the Hub's quantization tags and model name, prioritizing the original publisher and then popular conversions. Check the publisher and license before you deploy. If the search finds no match, paste a direct single-file GGUF link or try a different region or GPU.
   - Select **Ajukan kenaikan kuota** to request additional GPUs or **Status pengajuan** to review the latest request. You can open this dialog even while prices are unavailable. [See the steps below](#request-gpu-quota).
3. In Cloud Shell, check the project and account, confirm the cost and click **Buat VM dan deploy**. The server checks the model and spec again before queuing creation and enabling the Compute Engine and IAP APIs. The card shows installation, download and server readiness. Status refreshes every three seconds during deployment.
4. Choose **Buka Chat** on the VM card once the model is ready. The chat uses that VM's deployed model automatically. **Chat baru** starts another conversation on the same VM. Each deployment has separate history and drafts, even when two VMs run the same model. **Riwayat chat** opens saved conversations on a stopped VM. Export any conversations you want to keep before deleting the VM. Restart the dashboard with the same account, project and database to resume monitoring.
5. **Matikan** stops compute charges after shutdown. Disk charges continue. **Nyalakan** restarts the VM using cached weights. **Hapus VM** requires typing the name and deletes the VM, boot disk, dedicated firewall rule and provider. It leaves the project APIs enabled.

> [!IMPORTANT]
> Closing Cloud Shell, signing out, or seeing **Gagal** does not stop a running VM. Check the inventory and delete unwanted resources. Keep the dashboard database until cleanup is complete. If installation fails, check outbound internet access and disk space, then stop and start to rerun the startup script. **Coba lagi** retries creation or checks an existing VM without resetting its disk.

**Requirements.** Use a billing-enabled project with the default VPC and regional subnet, quota for the selected machine, ephemeral external IPv4 for downloads, and permission to use guest attributes. The account needs permission to read project and regional quotas (`compute.projects.get`, `compute.regions.get`), use the project for API requests (`serviceusage.services.use`), enable services, create and manage instances and disks, use the subnet and external IP, manage the dedicated firewall rule, read [guest attributes](https://docs.cloud.google.com/compute/docs/metadata/manage-guest-attributes), and open [IAP TCP tunnels](https://docs.cloud.google.com/iap/docs/using-tcp-forwarding) to port 11435. The dashboard does not grant IAM roles. CPU VMs run Debian 12. GPU VMs use Ubuntu 24.04, NVIDIA drivers and the NVIDIA Container Toolkit. Neither has an attached service account. Model servers listen on loopback. Nginx accepts model listing, chat and transcription through IAP from `35.235.240.0/20` with a per-VM credential. Protect the database and access to VM metadata, which contains the startup script and credential.

**Model support.** The planner prefers Q4_K_M for GGUF. [Ollama](https://huggingface.co/docs/hub/ollama) serves text GGUFs such as [Qwen2.5 0.5B](https://huggingface.co/Qwen/Qwen2.5-0.5B-Instruct-GGUF). For Safetensors, the planner checks the Hub task and architecture and pins the revision. Safetensors GPU deployments use an L4 or A100. Check the model license before use.

- For multimodal GGUFs, [llama.cpp](https://github.com/ggml-org/llama.cpp/blob/master/docs/multimodal.md) loads the main file and an image projector (`mmproj`) from the same repository and revision. Both count toward the estimated memory and disk. For example, paste [Gemma 4 E4B IT GGUF](https://huggingface.co/unsloth/gemma-4-E4B-it-GGUF) and select **CPU hemat**. The dashboard selects `mmproj-F16.gguf` when available. It checks image support and runs a small test image through chat before marking the VM ready. The 4,096-token context includes images and text.
- Existing text deployments retain their original startup script. To use the new image runtime, create a new multimodal VM. Stop or remove any old VM you no longer need to avoid extra charges.

- [vLLM](https://docs.vllm.ai/en/v0.35.0/models/supported_models/) serves compatible text models (2,048 tokens), vision models such as [Gemma 4 E4B](https://huggingface.co/google/gemma-4-E4B-it) (4,096 tokens), and Whisper transcription.
- The offline Transformers worker processes the latest input for sequence-to-sequence generation, text or image classification and text embeddings. Embeddings use mean pooling and L2 normalization. Tokenized inputs are limited to 512 tokens or the model's shorter limit.
- The planner supports standard `model*.safetensors` weights or one main GGUF with an optional matching projector. Private repositories, custom Python code, split GGUF, projectors from other repositories and multi-GPU deployments are unsupported. A matching size or Hub task cannot guarantee runtime compatibility, a chat template, sufficient memory, quota or [zonal capacity](https://docs.cloud.google.com/compute/docs/regions-zones/gpu-regions-zones).

**Images and voice.** In a compatible chat, paste an image with **Ctrl+V** or choose **Lampirkan gambar**. Review the preview before sending. **Dikte** inserts editable Indonesian text at the cursor. It requires microphone access on HTTPS or localhost and a browser with [speech recognition](https://developer.mozilla.org/en-US/docs/Web/API/SpeechRecognition). The browser may use a remote speech service. For transcription on your own Whisper VM, open **Transkripsi suara** on its card. Stopping a recording sends up to two minutes of audio through IAP to that VM.

#### Request GPU quota

1. Select a GPU machine and region under **Daftar VM → Buat VM & deploy model**. Open **Ajukan kenaikan kuota**. If prompted, confirm **Aktifkan Cloud Quotas API** for the displayed Cloud Shell project. This activation is separate from the Cloud Billing price lookup.
2. When both limits are insufficient, review the combined form and click **Kirim kedua pengajuan** once. For one L4 in Singapore with both limits at zero, the form proposes **1** globally and **1** for the regional L4 limit. Both limits apply to the same GPU. The dashboard fills in the contact email and drafts an editable justification from the selected model, workload, estimated VRAM, machine, GPU and region. Editing the limits updates the automatic draft. **Isi ulang otomatis** restores it after a manual edit.
   - Google decides each request separately. If one fails, use **Coba lagi** on that scope. The other request keeps its status. For an individual increase, use **Ajukan** next to a scope. When reviewing previous decisions, **Ajukan global & regional** reopens the combined form if both increases are still needed and eligible. Submitting a request does not create a VM.
3. The dialog shows the latest matching [Google quota preference](https://docs.cloud.google.com/docs/quotas/implement-common-use-cases), tracking ID, decision details and effective Compute Engine limit for each scope. Open the same GPU and region again after a restart to check progress. The status view refreshes every minute during review or while a new limit is taking effect. Select **Periksa status** for an immediate refresh.
4. Select **Kembali & periksa kuota VM** to refresh prices and availability. Deployment still requires enough effective quota in both scopes and a separate cost confirmation. Google can approve a lower limit or deny an increase. A quota grant does not reserve physical GPUs.

The current Cloud Shell account needs project lookup and quota read access (`resourcemanager.projects.get`, `cloudquotas.quotas.get`), plus `cloudquotas.quotas.update` for requests and `serviceusage.services.enable` to activate the API. Review [Google's quota permissions](https://docs.cloud.google.com/docs/quotas/permissions) and [billing eligibility](https://docs.cloud.google.com/docs/quotas/view-manage). Use a paid billing account. Keep contact details in the email field and secrets out of the justification.

**Gated Hugging Face models.** For [Llama 3.1 8B Instruct](https://huggingface.co/meta-llama/Llama-3.1-8B-Instruct) and other [gated repositories](https://huggingface.co/docs/hub/models-gated), the VM form can show estimates while you wait for the model author to approve your account.

1. Sign in on the model page, review the license and request access. Approval belongs to the individual Hugging Face account.
2. Paste the model link into the VM form. The dashboard checks the saved Hub token first, then the enabled built-in Hugging Face Provider on the official router if there is no Hub token. A token limited to Inference Providers might lack permission to read the weights.
3. If needed, create a [fine-grained read token](https://huggingface.co/settings/tokens) scoped to the model with the approved account. Enter it under **Token baca Hugging Face** and select **Hubungkan & periksa**. Use HTTPS or localhost. Choose **Cek ulang akses** after approval. The server verifies file access again before provisioning.
4. Keep the dashboard running through **Sinkronisasi Hugging Face**. The VM receives temporary download links and small files for the pinned revision through IAP. The Hub token stays on the dashboard. The transfer waits up to ten minutes for the dashboard and supports up to 128 files and 32 MiB of inline files. Gated GGUF import needs extra space for the original file.
5. **Ganti token** replaces the dedicated Hub token. **Hapus token Hub** removes this token and leaves the Provider credential intact. To revoke a token, use Hugging Face settings. Downloaded weights stay on the VM disk until you delete the VM.

This is a shared workspace connection. The dedicated token is stored encrypted with the dashboard secret. Protect the database and secret key and give dashboard access only to trusted users who are authorized to use the model.

**Cost estimates.** Cloud Shell reads on-demand public USD rates from the [Cloud Billing Pricing API](https://docs.cloud.google.com/billing/docs/reference/pricing-api/rest/v1beta/skus.price/get) using its existing account. The server maps the selected zone to [E2](https://cloud.google.com/skus/sku-groups/on-demand-e2-vms), [N1](https://cloud.google.com/skus/sku-groups/on-demand-n1-vms) with [T4](https://cloud.google.com/skus/sku-groups/on-demand-t4-gpus), [G2 with L4](https://cloud.google.com/skus/sku-groups/on-demand-g2-vms), or [A2 with A100](https://cloud.google.com/skus/sku-groups/on-demand-a2-vms) SKUs. The estimate adds vCPU, RAM, one GPU where applicable, [in-use IPv4](https://cloud.google.com/vpc/pricing-announce-external-ips) and [balanced disk](https://cloud.google.com/skus/sku-groups/on-demand-balanced-persistent-disk) prorated over 730 hours. Taxes, data transfer, discounts and contract pricing are excluded. The Cloud Shell form waits for a complete price. Only local previews use sample rates.

**GPU quota.** The server reads [Compute Engine quotas](https://docs.cloud.google.com/compute/resource-usage#gpu_quota) before queueing and again before provisioning, including retries and restarts. It checks the standard regional metric for the selected GPU and the project-wide `GPUS_ALL_REGIONS` limit. Missing or unverifiable quota blocks GPU provisioning. CPU deployment skips GPU checks. A successful check does not reserve capacity or guarantee availability at creation time.

## Host on Compute Engine

Use [Cloud Shell](https://console.cloud.google.com/cloudshell) to create a Compute Engine VM and reach it through an SSH tunnel. The dashboard stays on the VM when you close the browser. You can leave inbound web ports 80 and 443 closed.

> [!IMPORTANT]
> This example creates a **billable VM** in Jakarta (`asia-southeast2-a`) with a 30 GB disk and an external IP. You need active billing, permission to enable the Compute Engine API and create a VM, and SSH access with `sudo`. The commands assume the default VPC allows SSH from Cloud Shell.

### Create the VM

**In Cloud Shell**, check the active project before creating resources.

```sh
gcloud config get-value project
```

If the ID is wrong, run `gcloud config set project YOUR_PROJECT_ID` with your project ID. If you already have a running VM named `llm-dashboard` in this zone, [connect to it](#connect-over-ssh).

```sh
gcloud services enable compute.googleapis.com &&
gcloud compute instances create llm-dashboard \
  --zone=asia-southeast2-a \
  --machine-type=e2-medium \
  --image-family=debian-12 \
  --image-project=debian-cloud \
  --boot-disk-size=30GB \
  --boot-disk-type=pd-balanced \
  --no-service-account \
  --no-scopes
```

Wait for `RUNNING`. This VM has no attached service account. For your first chat, you can [use a Hugging Face token](#try-hugging-face). To deploy models to Cloud Run later, [connect a Google account](#connect-google-cloud) or attach a service account with the required permissions.

### Connect over SSH

**In Cloud Shell**, open an [SSH session](https://docs.cloud.google.com/sdk/gcloud/reference/compute/ssh) that forwards port 8080 in Cloud Shell to port 80 on the VM.

```sh
gcloud compute ssh llm-dashboard --zone=asia-southeast2-a \
  -- -o ExitOnForwardFailure=yes -L 127.0.0.1:8080:127.0.0.1:80
```

On the first connection, follow the prompts to create an SSH key. Once the prompt changes from `@cloudshell` to `@llm-dashboard`, you're on the VM. **Keep this session open** and run the installer below. If the dashboard is already installed, [open Web Preview](#cloud-shell-web-preview).

## Install on a VM

The installer supports **Ubuntu or Debian x86_64 (amd64)** with systemd, SSH, `sudo`, `curl`, and internet access. Run it as your regular SSH user. You don't need Git, Rust, or a registry login.

### 1. Download and install

**On the VM**, run this command for private access, including Cloud Shell Web Preview. If you have a public domain, use the HTTPS option below instead.

```bash
setup=$(curl -fsSL https://github.com/mdaninas/llm-opensource-infra-setter/releases/latest/download/install.sh) && bash -c "$setup"
```

The [installer](install.sh) downloads the [latest VM package](https://github.com/mdaninas/llm-opensource-infra-setter/releases/latest), verifies its SHA-256 checksum, extracts it to `~/llm-dashboard`, and runs `init.sh`. It installs Docker and Compose if needed, loads the bundled dashboard and Caddy images, and waits for `/api/health` to respond before showing the dashboard URL.

<details>
<summary>Install with a public HTTPS domain</summary>

Point your domain to the VM's external IP and allow inbound TCP ports 80 and 443. Replace `llm.example.org` with your domain, without `https://`, in the command below.

```bash
setup=$(curl -fsSL https://github.com/mdaninas/llm-opensource-infra-setter/releases/latest/download/install.sh) && bash -c "$setup" -- llm.example.org
```

[Caddy](https://caddyserver.com/docs/automatic-https) obtains the HTTPS certificate. For an existing private installation, see [how to change the access settings](#update-and-back-up).

</details>

<details>
<summary>Install manually or use a package you already downloaded</summary>

If you copied both release files into your home directory, skip the two `curl` lines. When `init.sh` asks for a domain, press Enter for private access or enter your domain for HTTPS.

```bash
cd "$HOME"
base=https://github.com/mdaninas/llm-opensource-infra-setter/releases/latest/download
pkg=llm-dashboard-linux-amd64.tar.gz

curl -fSL "$base/$pkg" -o "$pkg" &&
curl -fsSL "$base/$pkg.sha256" -o "$pkg.sha256" &&
sha256sum -c "$pkg.sha256" &&
tar -xzf "$pkg" &&
bash llm-dashboard/init.sh
```

</details>

### 2. Open the dashboard

Once the installer prints a URL, follow the instructions for [Cloud Shell](#cloud-shell-web-preview), [a local SSH tunnel](#ssh-from-your-own-computer), or [a public domain](#public-https).

#### Cloud Shell Web Preview

The [Cloud Shell SSH command](#connect-over-ssh) already opened the tunnel. Skip the installer's `localhost:18080` instructions. **On the VM**, let Caddy accept the preview hostname while keeping the web ports bound to the VM's loopback address.

```bash
cd ~/llm-dashboard &&
sudo env CADDY_SITE=:80 CADDY_BIND=127.0.0.1 \
  docker compose up -d --no-deps caddy
```

In the **Cloud Shell toolbar**, click **Web Preview → Preview on port 8080**. [Web Preview](https://docs.cloud.google.com/shell/docs/using-web-preview) opens a new browser tab through your Google account. Return to the SSH terminal to [get your password](#3-sign-in).

The command overrides Caddy's hostname for the running container and leaves `.env` unchanged. Repeat it after running the installer or `init.sh` again. Keep `CADDY_SITE=http://localhost` in `.env` for private installs.

#### SSH from your own computer

If you connected directly from your computer, run this command **in a local terminal**. Replace `USER` and `VM_IP` with the SSH username and address you use to reach the VM.

```bash
ssh -N -L 18080:127.0.0.1:80 -o ExitOnForwardFailure=yes USER@VM_IP
```

Keep the tunnel open and visit [http://localhost:18080](http://localhost:18080/#instances) in your browser.

#### Public HTTPS

Open the HTTPS address printed by the installer. You can close the SSH session after retrieving your password.

### 3. Sign in

**On the VM**, display the generated password in a private terminal.

```bash
grep '^APP_PASSWORD=' ~/llm-dashboard/.env
```

Copy the value after `=` into the password field and select **Masuk** (Sign in). Save the password in a password manager. The guide uses the Indonesian button names you will see on screen, with English translations.

**Choose your first model.** [Hugging Face](#try-hugging-face) is the shortest path if you already have a token. Choose [Cloud Run](#deploy-to-cloud-run) to run a model in your own Google Cloud project. Installing the dashboard alone creates no Cloud Run services.

### Reconnect or stop the VM

For a [dedicated Compute Engine host](#host-on-compute-engine), run these commands **in Cloud Shell** with the same project selected. If your prompt still shows `@llm-dashboard`, type `exit` to close the tunnel and return to Cloud Shell. **Closing SSH leaves the VM running.**

| Goal | What to do |
| --- | --- |
| Reopen a running dashboard | [Reconnect over SSH](#connect-over-ssh), then select **Web Preview → Preview on port 8080**. |
| Stop the VM | `gcloud compute instances stop llm-dashboard --zone=asia-southeast2-a` |
| Start it again | `gcloud compute instances start llm-dashboard --zone=asia-southeast2-a`, then reconnect over SSH and open Web Preview. |

The containers restart automatically and reuse the saved data. [Disk charges continue while the VM is stopped](https://docs.cloud.google.com/compute/docs/instances/stop-start-instance). Any Cloud Run services you deployed are independent of the VM.

## Try Hugging Face

1. Create a [Hugging Face token](https://huggingface.co/settings/tokens) with **Make calls to Inference Providers** enabled.
2. Open **Provider**, find **Hugging Face**, and click **Hubungkan** (Connect).
3. Paste the token and click **Simpan dan aktifkan** (Save and enable).
4. Open **Provider → Hugging Face → Buka Chat** and use **Cari model** (Search models) to pick a model. You can also enter a model ID such as `openai/gpt-oss-20b:groq` if your provider supports it.
5. Send a short prompt. For example, try “Explain how a solar eclipse works in two sentences.”

You can also set `HF_TOKEN` or `OPENAI_API_KEY` in `.env` and rerun the installer. For a custom OpenAI-compatible provider, enter its base URL ending in `/v1` and a model ID it serves.

## Deploy to Cloud Run

Open **Server & VM → Model di Cloud Run**. Choose **Qwen2.5 0.5B** or **SmolLM2 360M**. Each model runs on its own private Cloud Run service using Ollama. The service runs at most one instance with 2 vCPUs and 4 GiB of memory, and can scale to zero when idle.

> **Shared access and costs**
>
> Everyone who can sign in to this dashboard can use its Google Cloud connection. Share the password only with trusted operators. Deploying a service, testing a connection, or sending a prompt can incur Google Cloud charges.

### Connect Google Cloud

The dashboard connects automatically when it runs in Cloud Shell or on a VM with a service account. Otherwise, sign in with Google.

**In Cloud Shell — automatic.** The [launcher](#google-cloud-quickstart) uses the account that `gcloud` is authorized for. The page shows **Terhubung otomatis lewat Cloud Shell** (Connected automatically through Cloud Shell) with that account. [Create a service](#create-and-test-a-service). To use another account, run `gcloud auth login` and `gcloud config set account ACCOUNT`, then refresh the page. If you connect a Google account through OAuth, it takes precedence.

**Option A — Use the VM's service account.** On Compute Engine, attach a service account to the VM, use the `cloud-platform` access scope, and grant the [permissions below](#google-cloud-permissions). When you see **Identitas server Google Cloud** (Google Cloud server identity), [create a service](#create-and-test-a-service).

The dashboard only shows this identity when the VM's service account has the `cloud-platform` scope.

**Option B — Sign in with Google.** Use this when hosting elsewhere or when you want a different Google identity.

1. Click **Siapkan login Google** (Set up Google sign-in). In Cloud Shell, or if the VM already has a service account, expand **Gunakan akun Google lain** (Use another Google account) first.
2. In [Google Auth Platform](https://console.cloud.google.com/auth/clients), configure the consent screen and create a **Web application** OAuth client. If the app is in testing, add your account under **Audience**.
3. Copy the exact redirect URI shown by the dashboard into **Authorized redirect URIs**. A hosted dashboard might use `https://llm.example.org/oauth/google/callback`.
4. Enter the client ID and client secret in the dashboard. Click **Simpan konfigurasi** (Save configuration).
5. Click **Hubungkan akun Google** (Connect Google account), then **Lanjutkan ke Google** (Continue to Google). Review and approve the requested permissions.

For server-managed OAuth, set `GOOGLE_OAUTH_CLIENT_ID`, `GOOGLE_OAUTH_CLIENT_SECRET`, and `GOOGLE_OAUTH_REDIRECT_URI` in `.env`. See Google's [web server OAuth guide](https://developers.google.com/identity/protocols/oauth2/web-server).

### Google Cloud permissions

Use a project with active billing. Ask your Google Cloud administrator to check the following access for your chosen connection.

| Task | Who needs access | Role or permission |
| --- | --- | --- |
| Create, view, and delete services | Cloud Shell account, VM service account, or connected Google user | Cloud Run Developer on the project |
| Assign the model's runtime identity | Same deployer | Service Account User on the runtime service account |
| Call a private model | Cloud Shell account, VM service account, or the service account used for OAuth calls | Cloud Run Invoker on the service or project |
| Request an identity token with OAuth | Connected Google user | Service Account OpenID Connect Identity Token Creator on the calling service account |
| Enable missing APIs | Person or account enabling them | `serviceusage.services.enable` on the project |

To choose specific accounts, set `CLOUD_RUN_SERVICE_ACCOUNT` for the model and `CLOUD_RUN_INVOKER_SERVICE_ACCOUNT` for calls made through OAuth. For details, see [private service authentication](https://docs.cloud.google.com/run/docs/authenticating/service-to-service), [service account permissions](https://docs.cloud.google.com/iam/docs/service-account-permissions), and [enabling APIs](https://docs.cloud.google.com/service-usage/docs/enable-disable).

### Create and test a service

1. Click **Deploy model** and select a project. To enter one manually, choose **Masukkan Project ID lain…** and use a project ID such as `team-models-123`. The numeric project number will fail validation.
2. Review the billing and API checks. If prompted, select **Aktifkan API yang diperlukan** (Enable required APIs), then **Ya, aktifkan API** (Confirm). OAuth calls also need the IAM Service Account Credentials API. Keep the dialog open while the dashboard checks activation automatically. If the check times out, select **Periksa lagi**. If Google denies activation, check the account's [project permissions](#google-cloud-permissions).
3. Once **Cloud Run API aktif** appears, choose a region, service name, and model. Review the resources and cost confirmation, then click **Buat layanan Cloud Run** (Create Cloud Run service). If the new API setting takes time to reach Cloud Run, the dashboard retries for up to two minutes.
4. Wait for **Siap** (Ready), then select **Pakai di Chat** (Use in Chat). The first reply can take a few minutes because a new instance downloads the model weights.

The dashboard saves deployment status in SQLite and resumes monitoring after a restart. **Disconnecting Google leaves deployed services running.** To remove a service, click **Hapus** (Delete), enter its exact name, and confirm with **Hapus deployment** (Delete deployment).

## Dashboard pages

| Page | What you can do |
| --- | --- |
| **Daftar VM** | Inspect existing Compute Engine instances and their power states. |
| **Cek spek minimum** | Estimate memory and disk requirements before deployment. |
| **Buka Chat** | Open a deployment's own conversation history from **Daftar VM**. For external models, use **Provider → Buka Chat**. |
| **Server & VM** | Monitor resource usage, manage deployments, and configure optional VM power controls. |

## Update and back up

These steps apply to the VM package. For a dashboard running directly in Cloud Shell, use the [Cloud Shell update and backup instructions](#google-cloud-quickstart).

**Install a newer release.** Back up your data, then rerun the [one-line command](#1-download-and-install) as the same SSH user. It reuses your existing `.env`, access settings, password, and Docker volumes. The installer stops if `~/llm-dashboard` contains a source checkout.

**Apply configuration changes.** After editing `~/llm-dashboard/.env`, run `bash ~/llm-dashboard/init.sh`. This reuses the package already on the VM. To switch from SSH to HTTPS, set the following values with your own domain. Update the OAuth redirect URI in Google and the dashboard if you use OAuth.

```dotenv
CADDY_SITE=llm.example.org
CADDY_BIND=0.0.0.0
COOKIE_SECURE=true
```

**Back up the workspace.** From `~/llm-dashboard`, run `sudo docker compose stop app`, copy the entire `llm-dashboard_dashboard-data` volume and the `.env` file to protected storage, then run `sudo docker compose start app`. Keep the database and its secret key together. Backups can contain conversations, tokens, and passwords.

> **Avoid `docker compose down -v`.** The `-v` flag deletes the volumes containing dashboard data and Caddy certificates.

## Troubleshooting

| Problem | What to check |
| --- | --- |
| Direct Cloud Shell preview is unavailable | In a second Cloud Shell tab, run `curl -fsS http://127.0.0.1:8080/api/health`. Look for `"ok":true`. If the session ended, restart the launcher. If another app uses port 8080, use `--port 8081` and preview that port. |
| SSH fails just after VM creation | Wait for Debian to finish booting, then retry. For connection diagnostics, run `gcloud compute ssh llm-dashboard --zone=asia-southeast2-a --troubleshoot` in Cloud Shell. |
| VM preview is blank or unreachable | Check that the [SSH tunnel](#connect-over-ssh) is open and the preview port is 8080. On the VM, run `curl -fsS http://localhost/api/health`. If it returns `"ok":true`, repeat the [Caddy command for Web Preview](#cloud-shell-web-preview). |
| SSH cannot forward port 8080 | Change `127.0.0.1:8080` to `127.0.0.1:8081` in the SSH command and choose port 8081 in Web Preview. Leave the VM destination at `127.0.0.1:80`. |
| `curl: command not found` | Run `sudo apt-get update && sudo apt-get install -y curl ca-certificates`, then retry the installer. |
| The checksum fails | Download the archive and its matching `.sha256` file from the same [release](https://github.com/mdaninas/llm-opensource-infra-setter/releases) and verify again before extracting. |
| The installer reports a missing `images.tar` | Choose the asset named `llm-dashboard-linux-amd64.tar.gz`. GitHub's *Source code* archives only contain source files. |
| The private URL does not open | Keep the SSH tunnel running on your computer and open `http://localhost:18080`. If you change the local port, use that port in the browser too. |
| HTTPS is unavailable | Check that the domain points to the VM's external IP and that TCP ports 80 and 443 are reachable. Check the Caddy logs below. |
| Cloud Shell still asks to connect Google Cloud | In the Cloud Shell terminal, run `gcloud auth list` and check that an account is active. If none is, run `gcloud auth login`. Restart the launcher and click **Authorize** if Cloud Shell asks. |
| The project list is empty | Check project read access. For OAuth, enable the [Cloud Resource Manager API](https://console.cloud.google.com/apis/library/cloudresourcemanager.googleapis.com) in the project that owns your OAuth client. You can also enter the project ID manually. |
| The model is ready but Chat returns a permission error | Check the calling service account's Cloud Run Invoker role and, for OAuth, the user's token creation role. |

To check the containers and their latest logs, run these commands on the VM.

```bash
cd ~/llm-dashboard
sudo docker compose ps
sudo docker compose logs --tail=50 app caddy
```

## Local development

The following commands use a **source checkout**. Run them from the repository root. If you installed the VM package, you can skip this section.

### Run with Docker Compose

Use Docker Engine and Compose v2 or later. Copy [`.env.example`](.env.example) to `.env` and set a strong `APP_PASSWORD`. Keep the default local address and cookie settings for development.

```bash
docker compose up -d --build
docker compose ps
```

Open [http://localhost](http://localhost). Caddy forwards requests to the dashboard on port 8080 inside Docker. Compose sets `TRUST_PROXY=true` so the dashboard can use the client IP forwarded by Caddy for login rate limiting.

### Run with Rust

Install stable Rust, a C/C++ compiler, and CMake. Run `cargo run --locked --bin llm-dashboard`, then open [http://127.0.0.1:8080](http://127.0.0.1:8080). The standalone binary uses `./data` by default. Set `DATA_DIR` to change it. Keep the server on loopback when `APP_PASSWORD` is empty.

For a Windows release build, run `cargo build --release --locked --bin llm-dashboard` and launch `target/release/llm-dashboard.exe`. The Rust binary includes the web interface.

### Run the tests

```bash
cargo test --locked
cargo build --locked --bin llm-dashboard --example mock_llm
python tests/api_smoke.py
python tests/install_smoke.py
python tests/init_smoke.py
python tests/cloudshell_smoke.py
node --test tests/infra.test.mjs
```

Use Python 3. The API tests start temporary dashboard and mock model processes. The installer tests use Bash and temporary directories. They also check the Compose configuration when the Docker CLI is available. On Windows, set `BASH_EXE` to the path of Git Bash. The Cloud Shell test requires a VM release archive and checksum in `target/` and runs the extracted server on Linux x86_64.

### How releases work

Each push to `main` runs the [package workflow](.github/workflows/package.yml). GitHub Actions builds the Linux amd64 image, bundles it with Caddy, installs the archive on a clean runner, and checks `/api/health`. After the tests pass, it publishes two formats.

- [GitHub Releases](https://github.com/mdaninas/llm-opensource-infra-setter/releases) provides the installer, VM archive, and SHA-256 checksum.
- [GitHub Packages](https://github.com/mdaninas/llm-opensource-infra-setter/pkgs/container/llm-opensource-infra-setter) provides the dashboard image at `ghcr.io/mdaninas/llm-opensource-infra-setter:latest`. Use the `sha-<full-commit-sha>` tag to pin a build. Access depends on [registry visibility](https://docs.github.com/en/packages/working-with-a-github-packages-registry/working-with-the-container-registry).

## Optional infrastructure tools

These tools require the full source checkout. Expand only the sections you need.

<details>
<summary>Create a Compute Engine VM with a static IP, public HTTPS ports, and power controls</summary>

Run the following commands from an operator machine with Bash and the Google Cloud CLI. Replace `your-project-id` with a project that has active billing. Your account needs permission to create VMs, external IPs, firewall rules, service accounts, and custom roles. **These commands create billable resources.**

```bash
export GCP_PROJECT=your-project-id
export GCP_INSTANCE=llm-dashboard-vm
export GCP_ZONE=asia-southeast2-a
bash deploy/gcp/create-vm.sh cpu
```

The CPU profile uses a Debian `e2-standard-4` VM. For a custom VPC, set `GCP_NETWORK` and `GCP_SUBNET` before running the script. The subnet must be in the VM's region.

The script reserves a static IP, opens ports 80 and 443 for the tagged VM, and grants its service account permission to read, start, and stop that instance through the `vmPowerOperator` role. Cloud Run deployment requires [separate permissions](#google-cloud-permissions).

Point your domain's DNS A record to the printed IP, arrange SSH access, then [install the package](#install-on-a-vm) on the VM. See [instance IAM bindings](https://docs.cloud.google.com/sdk/gcloud/reference/compute/instances/add-iam-policy-binding).

</details>

<details>
<summary>Run vLLM on an NVIDIA GPU</summary>

For a new GPU VM, check [available GPU zones](https://docs.cloud.google.com/compute/docs/regions-zones/gpu-regions-zones) and your quota. Set the same project and instance variables as in the CPU example. Choose a CUDA image family, then run **one** GPU profile in place of the CPU profile.

```bash
gcloud compute images list --project=deeplearning-platform-release \
  --filter='family~common-cu AND status=READY' --format='table(family,name)'
export GCP_GPU_IMAGE_FAMILY=your-image-family
export GCP_ZONE=asia-southeast2-a
bash deploy/gcp/create-vm.sh t4
```

The T4 profile uses an `n1-standard-8` VM with one T4. For an L4 on a `g2-standard-8` VM, choose a supported zone and use the `l4` profile.

On the GPU host, verify that `nvidia-smi -L` works. In the full source directory, configure `.env` with a password, access settings, and `VLLM_MODEL`. Run `bash deploy/gcp/setup-vm.sh gpu` for both installation and updates. The script installs the [NVIDIA Container Toolkit](https://docs.nvidia.com/datacenter/cloud-native/container-toolkit/latest/install-guide.html) if needed.

For a host that already has Docker and the toolkit, you can run Compose directly.

```bash
docker compose -f docker-compose.yml -f docker-compose.gpu.yml up -d --build
docker compose -f docker-compose.yml -f docker-compose.gpu.yml logs -f vllm
```

Choose a [vLLM image](https://docs.vllm.ai/en/stable/deployment/docker/) compatible with your CUDA driver using `VLLM_IMAGE`. The GPU configuration uses FP16, a separate model cache volume, and `VLLM_MAX_MODEL_LEN` to limit the context length.

</details>

<details>
<summary>Start and stop the dashboard VM with Starter</summary>

Starter is a separate Cloud Run web app that stays reachable when the dashboard VM is off. It uses a password stored in Secret Manager. The deployment script creates a publicly reachable sign-in page, so choose a strong, unique password.

First, set up the dashboard with HTTPS and the instance-level `vmPowerOperator` role from `create-vm.sh`. On the operator machine, keep `GCP_PROJECT`, `GCP_ZONE`, and `GCP_INSTANCE` set to the target VM. Review the [Cloud Run source deployment requirements](https://docs.cloud.google.com/run/docs/deploying-source-code) and [Secret Manager setup](https://docs.cloud.google.com/run/docs/configuring/services/secrets).

```bash
export DASHBOARD_URL=https://llm.example.org
bash deploy/gcp/deploy-starter.sh
```

Enter the Starter password when prompted. On the dashboard VM, set `STARTER_URL` to the printed URL and `GCP_ENABLE_POWER=true` in `~/llm-dashboard/.env`. Run `bash ~/llm-dashboard/init.sh` to apply the settings.

Use **Server & VM** to configure idle shutdown or type `STOP` to stop the VM manually. In Starter, click **Hidupkan VM** (Start VM). Once the VM is running and the health check passes, click **Buka dashboard** (Open dashboard). The CLI alternative is `bash deploy/gcp/vm-power.sh status`, with `start` and `stop` also available.

To test Starter locally, start the dashboard first. In another terminal, run the following command and open [http://127.0.0.1:8081](http://127.0.0.1:8081).

```bash
GCP_FAKE=1 PORT=8081 STARTER_PASSWORD='local-test-only' DASHBOARD_URL=http://127.0.0.1:8080 \
  cargo run --locked --manifest-path starter/Cargo.toml
```

`GCP_FAKE=1` simulates VM power controls only. Model deployments still use real Google Cloud services. For a fixed schedule, see [Compute Engine instance schedules](https://docs.cloud.google.com/compute/docs/instances/schedule-instance-start-stop).

</details>
