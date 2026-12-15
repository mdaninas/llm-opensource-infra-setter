# LLM Test Dashboard

Chat with language models, compare their answers side by side, and run the same tests across several models. The dashboard saves conversations, test results, and performance metrics in SQLite.

Run the dashboard on a CPU-only VM. From your browser, connect to a hosted provider such as Hugging Face or deploy a private model to Google Cloud Run.

[Install on a VM](#install-on-a-vm) · [Try Hugging Face](#try-hugging-face) · [Deploy to Cloud Run](#deploy-to-cloud-run) · [Update](#update-and-back-up) · [Troubleshoot](#troubleshooting) · [Develop locally](#local-development)

## Install on a VM

Use an **Ubuntu or Debian x86_64 (amd64) VM** with systemd, SSH, `sudo`, `curl`, and internet access. Run the installer as your regular SSH user. You can skip Git, Rust, and registry login.

### 1. Download and install

**On the VM**, paste this single line for private access. For a public domain, use the HTTPS option below instead.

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

**Public HTTPS** — Open the HTTPS address printed by the installer, then [sign in](#3-sign-in).

**Private SSH access (default)** — The dashboard listens only on the VM's loopback interface. Run the following command **on your own computer**. Replace `USER` and `VM_IP` with the SSH username and address you use to reach the VM.

```bash
ssh -N -L 18080:127.0.0.1:80 -o ExitOnForwardFailure=yes USER@VM_IP
```

Keep the tunnel open and visit [http://localhost:18080](http://localhost:18080/#server) in your browser.

### 3. Sign in

**On the VM**, display the generated password in a private terminal.

```bash
grep '^APP_PASSWORD=' ~/llm-dashboard/.env
```

Copy the value after `=` into the password field and select **Masuk** (Sign in). Save the password in a password manager. The guide uses the Indonesian button names you will see on screen, with English translations.

**Choose your first model.** [Hugging Face](#try-hugging-face) is the shortest path if you already have a token. Choose [Cloud Run](#deploy-to-cloud-run) to run a model in your own Google Cloud project. Installing the dashboard alone creates no Cloud Run services.

## Try Hugging Face

1. Create a [Hugging Face token](https://huggingface.co/settings/tokens) with **Make calls to Inference Providers** enabled.
2. Open **Provider**, find **Hugging Face**, and click **Hubungkan** (Connect).
3. Paste the token and click **Simpan dan aktifkan** (Save and enable).
4. Open **Chat**, choose Hugging Face, and use **Cari model** (Search models) to pick a model. You can also enter a model ID such as `openai/gpt-oss-20b:groq` if your provider supports it.
5. Send a short prompt. For example, try “Explain how a solar eclipse works in two sentences.”

You can also set `HF_TOKEN` or `OPENAI_API_KEY` in `.env` and rerun the installer. For a custom OpenAI-compatible provider, enter its base URL ending in `/v1` and a model ID it serves.

## Deploy to Cloud Run

Open **Server & VM → Model di Google Cloud** (Models on Google Cloud). Choose **Qwen2.5 0.5B** or **SmolLM2 360M**. Each model runs on its own private Cloud Run service using Ollama. The service runs at most one instance with 2 vCPUs and 4 GiB of memory, and can scale to zero when idle.

> **Shared access and costs**
>
> Everyone who can sign in to this dashboard can use its Google Cloud connection. Share the password only with trusted operators. Deploying a service, testing a connection, or sending a prompt can incur Google Cloud charges.

### Connect Google Cloud

Choose one of the following options. You can complete both through a browser.

**Option A — Use the VM's service account.** On Compute Engine, attach a service account to the VM, use the `cloud-platform` access scope, and grant the [permissions below](#google-cloud-permissions). When you see **Identitas server Google Cloud** (Google Cloud server identity), [create a service](#create-and-test-a-service).

**Option B — Sign in with Google.** Use this when hosting elsewhere or when you want a different Google identity.

1. Click **Siapkan login Google** (Set up Google sign-in). If the VM already has a service account, expand **Gunakan akun Google lain** (Use another Google account) first.
2. In [Google Auth Platform](https://console.cloud.google.com/auth/clients), configure the consent screen and create a **Web application** OAuth client. If the app is in testing, add your account under **Audience**.
3. Copy the exact redirect URI shown by the dashboard into **Authorized redirect URIs**. A hosted dashboard might use `https://llm.example.org/oauth/google/callback`.
4. Enter the client ID and client secret in the dashboard. Click **Simpan konfigurasi** (Save configuration).
5. Click **Hubungkan akun Google** (Connect Google account), then **Lanjutkan ke Google** (Continue to Google). Review and approve the requested permissions.

For server-managed OAuth, set `GOOGLE_OAUTH_CLIENT_ID`, `GOOGLE_OAUTH_CLIENT_SECRET`, and `GOOGLE_OAUTH_REDIRECT_URI` in `.env`. See Google's [web server OAuth guide](https://developers.google.com/identity/protocols/oauth2/web-server).

### Google Cloud permissions

Use a project with active billing. Ask your Google Cloud administrator to check the following access for your chosen connection.

| Task | Who needs access | Role or permission |
| --- | --- | --- |
| Create, view, and delete services | VM service account or connected Google user | Cloud Run Developer on the project |
| Assign the model's runtime identity | Same deployer | Service Account User on the runtime service account |
| Call a private model | VM service account or the service account used for OAuth calls | Cloud Run Invoker on the service or project |
| Request an identity token with OAuth | Connected Google user | Service Account OpenID Connect Identity Token Creator on the calling service account |
| Enable missing APIs | Person or account enabling them | `serviceusage.services.enable` on the project |

To choose specific accounts, set `CLOUD_RUN_SERVICE_ACCOUNT` for the model and `CLOUD_RUN_INVOKER_SERVICE_ACCOUNT` for calls made through OAuth. For details, see [private service authentication](https://docs.cloud.google.com/run/docs/authenticating/service-to-service), [service account permissions](https://docs.cloud.google.com/iam/docs/service-account-permissions), and [enabling APIs](https://docs.cloud.google.com/service-usage/docs/enable-disable).

### Create and test a service

1. Click **Deploy model** and select a project. To enter one manually, choose **Masukkan Project ID lain…** and use a project ID such as `team-models-123`. The numeric project number will fail validation.
2. Review the billing and API checks. If prompted, select **Aktifkan API yang diperlukan** (Enable required APIs), then **Ya, aktifkan API** (Confirm). OAuth calls also need the IAM Service Account Credentials API.
3. Choose a region, service name, and model. Review the resources and cost confirmation, then click **Buat layanan Cloud Run** (Create Cloud Run service).
4. Wait for **Siap** (Ready), then select **Pakai di Chat** (Use in Chat). The first reply can take a few minutes because a new instance downloads the model weights.

The dashboard saves deployment status in SQLite and resumes monitoring after a restart. **Disconnecting Google leaves deployed services running.** To remove a service, click **Hapus** (Delete), enter its exact name, and confirm with **Hapus deployment** (Delete deployment).

## Compare and evaluate models

| Page | What you can do |
| --- | --- |
| **Chat** | Stream a response and review saved messages, settings, and metrics. Choose a vision-capable model before attaching an image. |
| **Arena** | Send one prompt to several models and pick the best answer. |
| **Uji batch** (Batch tests) | Run a test suite, review automatic checks, score answers, and export a CSV. |
| **Metrik** (Metrics) | Compare time to first token, latency, throughput, and token counts. Estimated usage is marked when a provider omits it. |
| **Server & VM** | Monitor resource usage, manage deployments, and configure optional VM power controls. |

## Update and back up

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
| `curl: command not found` | Run `sudo apt-get update && sudo apt-get install -y curl ca-certificates`, then retry the installer. |
| The checksum fails | Download the archive and its matching `.sha256` file from the same [release](https://github.com/mdaninas/llm-opensource-infra-setter/releases) and verify again before extracting. |
| The installer reports a missing `images.tar` | Choose the asset named `llm-dashboard-linux-amd64.tar.gz`. GitHub's *Source code* archives only contain source files. |
| The private URL does not open | Keep the SSH tunnel running on your computer and open `http://localhost:18080`. If you change the local port, use that port in the browser too. |
| HTTPS is unavailable | Check that the domain points to the VM's external IP and that TCP ports 80 and 443 are reachable. Check the Caddy logs below. |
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
```

Use Python 3. The API tests start temporary dashboard and mock model processes. The installer tests use Bash and temporary directories. They also check the Compose configuration when the Docker CLI is available. On Windows, set `BASH_EXE` to the path of Git Bash.

### How releases work

Each push to `main` runs the [package workflow](.github/workflows/package.yml). GitHub Actions builds the Linux amd64 image, bundles it with Caddy, installs the archive on a clean runner, and checks `/api/health`. After the tests pass, it publishes two formats.

- [GitHub Releases](https://github.com/mdaninas/llm-opensource-infra-setter/releases) provides the installer, VM archive, and SHA-256 checksum.
- [GitHub Packages](https://github.com/mdaninas/llm-opensource-infra-setter/pkgs/container/llm-opensource-infra-setter) provides the dashboard image at `ghcr.io/mdaninas/llm-opensource-infra-setter:latest`. Use the `sha-<full-commit-sha>` tag to pin a build. Access depends on [registry visibility](https://docs.github.com/en/packages/working-with-a-github-packages-registry/working-with-the-container-registry).

## Optional infrastructure tools

These tools require the full source checkout. Expand only the sections you need.

<details>
<summary>Create a Compute Engine VM with the Google Cloud CLI</summary>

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
