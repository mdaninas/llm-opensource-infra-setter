# LLM Test Dashboard

Uji model OpenAI-compatible lewat chat streaming, bandingkan jawaban di Arena, atau jalankan satu suite ke beberapa model. Dashboard menyimpan percakapan, hasil uji, dan metrik di SQLite. Frontend disertakan dalam binary Rust.

## Instal paket di VM GCP

Unduh [paket Linux amd64](https://github.com/mdaninas/llm-opensource-infra-setter/releases/latest/download/llm-dashboard-linux-amd64.tar.gz) dari [GitHub Releases](https://github.com/mdaninas/llm-opensource-infra-setter/releases). Gunakan aset bernama `llm-dashboard-linux-amd64.tar.gz`. Aset ini memuat image dashboard dan Caddy serta skrip instalasi. Arsip otomatis *Source code* hanya berisi kode.

### Pemasangan pertama

Gunakan VM Debian atau Ubuntu **x86_64** dengan systemd dan akses `sudo`. Untuk inferensi di Cloud Run, dashboard cukup memakai CPU. VM memerlukan koneksi untuk pengunduhan, instalasi Docker bila belum ada, penerbitan sertifikat, dan penggunaan API cloud. Jika `curl` belum tersedia, jalankan `sudo apt-get update && sudo apt-get install -y curl ca-certificates`.

Jalankan perintah berikut dari direktori induk instalasi, misalnya direktori home di VM.

```bash
base=https://github.com/mdaninas/llm-opensource-infra-setter/releases/latest/download
pkg=llm-dashboard-linux-amd64.tar.gz
curl -fSL "$base/$pkg" -o "$pkg" &&
curl -fsSL "$base/$pkg.sha256" -o "$pkg.sha256" &&
sha256sum -c "$pkg.sha256" &&
tar -xzf "$pkg" &&
bash llm-dashboard/init.sh
```

Jika paket dan checksum sudah disalin ke VM, mulai dari langkah `sha256sum` menggunakan nama berkas yang sama. Skrip memuat `images.tar` ke Docker dan menjalankan Compose dengan `--no-build --pull never`. VM tidak memerlukan Git, Rust, atau login ke registry. Paket tidak membuat model maupun resource GCP berbayar secara otomatis.

Pilih cara akses saat skrip pertama kali berjalan.

- **Domain HTTPS** — masukkan nama domain, misalnya `llm.example.org`. Arahkan DNS ke IP eksternal VM dan izinkan TCP 80 serta 443. Caddy mengurus sertifikat. Untuk melewati pertanyaan, jalankan `bash llm-dashboard/init.sh llm.example.org`. [Panduan HTTPS Caddy](https://caddyserver.com/docs/automatic-https)
- **Privat lewat SSH** — tekan Enter atau gunakan `bash llm-dashboard/init.sh --local`. Ini juga pilihan bawaan untuk instalasi pertama tanpa terminal interaktif. Port web hanya terikat ke loopback VM. Di komputer Anda, buka terminal lain dan jalankan `ssh -N -L 18080:127.0.0.1:80 -o ExitOnForwardFailure=yes USER@IP_VM` dengan akun dan alamat SSH VM. Selama tunnel aktif, akses [dashboard privat](http://localhost:18080/#server).

Skrip membuat `.env` dengan izin `600` dan kata sandi acak, memasang Docker Engine serta Compose jika diperlukan, mengaktifkan Docker saat boot, menjalankan container, dan memeriksa `/api/health` melalui Caddy di VM. Untuk melihat kata sandi, jalankan `grep '^APP_PASSWORD=' llm-dashboard/.env` dari direktori induk di terminal pribadi VM. Simpan di pengelola kata sandi. Jangan unggah `.env` atau volume data.

Setelah login, buka **Server & VM → Model di Google Cloud**. Dashboard dapat memakai service account VM atau Google OAuth. Ikuti [panduan izin](#izin-project-dan-layanan) sebelum melakukan deployment. Skrip tidak mengubah IAM, DNS, firewall, atau kontrol daya VM.

### Pembaruan

Jalankan ulang blok pemasangan di atas dari direktori induk yang sama. Paket mengganti skrip dan image, serta mempertahankan `llm-dashboard/.env` dan volume Compose berisi SQLite, kunci sesi, dan sertifikat. Cadangkan data sebelum memperbarui. Hindari `docker compose down -v` karena opsi tersebut menghapus volume.

Dari folder `llm-dashboard`, jalankan `bash init.sh` bila hanya ingin mengulang instalasi paket yang sudah ada atau menerapkan konfigurasi baru.

Untuk berpindah dari mode privat ke domain, edit `.env` dan ubah `CADDY_SITE=llm.example.org`, `CADDY_BIND=0.0.0.0`, serta `COOKIE_SECURE=true`. Gunakan domain Anda lalu jalankan `bash init.sh` lagi. Jika memakai OAuth, perbarui juga alamat callback. Untuk diagnosis startup, jalankan `sudo docker compose ps` dan `sudo docker compose logs --tail=50 app caddy`.

### Penerbitan paket

Setiap push ke `main` menjalankan [Package dashboard](https://github.com/mdaninas/llm-opensource-infra-setter/actions/workflows/package.yml). GitHub Actions membangun image Linux amd64, mengemasnya dengan Caddy, lalu menguji instalasi dari arsip dan endpoint kesehatan. Setelah lulus, workflow menerbitkan dua hasil berikut.

- **GitHub Releases** memuat arsip VM dan checksum SHA-256 untuk pengguna yang ingin instalasi mandiri.
- **GitHub Packages** menyimpan image aplikasi `ghcr.io/mdaninas/llm-opensource-infra-setter:latest` dan tag `sha-<SHA commit lengkap>`. Untuk pemakaian image secara terpisah, akses mengikuti [visibilitas paket GHCR](https://docs.github.com/en/packages/working-with-a-github-packages-registry/working-with-the-container-registry).

## Menjalankan dashboard dan model di GCP

Dashboard dapat berjalan di komputer Anda sementara inferensi berjalan di project Google Cloud Anda. Di Windows, jalankan `target/release/llm-dashboard.exe` lalu buka [Server & VM](http://127.0.0.1:8080/#server). Untuk menjalankannya dari source, pasang Rust stable, compiler C/C++ dan CMake, lalu jalankan `cargo run --locked --bin llm-dashboard`.

### Hubungkan Google Cloud dari browser

Dashboard memakai satu koneksi Google untuk seluruh ruang kerja. Siapa pun yang diberi akses administrator dashboard dapat menjalankan operasi sesuai izin koneksi itu. Untuk hosting, aktifkan HTTPS dan `APP_PASSWORD`, pertahankan volume `/data`, dan simpan kunci sesi beserta database saat memindahkan instalasi.

- **Dashboard di Google Cloud.** Pasang service account pada host melalui Google Cloud Console. Di Compute Engine gunakan scope `cloud-platform` dan atur akses lewat IAM. Dashboard mendeteksi identitas host dari metadata. Administrator dapat langsung memilih project yang dapat diakses identitas itu.
- **Dashboard di laptop atau hosting lain.** Buka **Server & VM → Model di Google Cloud** dan pilih pengaturan koneksi Google. Pengelola membuat klien OAuth bertipe **Web application** di Google Auth Platform. Salin URL callback yang ditampilkan dashboard ke **Authorized redirect URIs**, lalu simpan Client ID dan Client Secret lewat formulir dashboard. Untuk hosting gunakan URL HTTPS domain publik, misalnya `https://llm.example.org/oauth/google/callback`. Untuk pengujian pada komputer sendiri gunakan URL loopback yang ditampilkan. Jika aplikasi OAuth berstatus *Testing*, tambahkan akun penguji di bagian **Audience**. [Klien Google OAuth](https://console.cloud.google.com/auth/clients) · [Panduan OAuth aplikasi web](https://developers.google.com/identity/protocols/oauth2/web-server)

Klik tombol hubungkan akun dan setujui izin di halaman Google. Aplikasi menyimpan koneksi untuk pekerjaan deployment yang terus berjalan setelah tab browser ditutup. Pengelola juga bisa memasok konfigurasi aplikasi lewat pengaturan hosting `GOOGLE_OAUTH_CLIENT_ID`, `GOOGLE_OAUTH_CLIENT_SECRET`, dan `GOOGLE_OAUTH_REDIRECT_URI`. Daftarkan callback domain baru di Google ketika memindahkan dashboard.

Agar daftar project dapat dimuat, aktifkan Cloud Resource Manager API di project yang menaungi klien OAuth dan pastikan akun terhubung dapat membaca project tujuan. [Buka Cloud Resource Manager API di Console](https://console.cloud.google.com/apis/library/cloudresourcemanager.googleapis.com)

### Izin project dan layanan

Pilih project dengan billing aktif dari daftar. Form memeriksa API dan menyediakan aktivasi setelah dikonfirmasi. Gunakan tautan Billing atau IAM di Google Cloud Console jika project memerlukan penautan akun billing atau pemberian izin. Untuk menyalakan API, akun yang melakukan aktivasi memerlukan izin `serviceusage.services.enable`. [Aktivasi API di Google Cloud](https://docs.cloud.google.com/service-usage/docs/enable-disable)

- Identitas pengelola membutuhkan izin membuat, membaca, dan menghapus layanan Cloud Run, serta menggunakan identitas runtime model. Contoh peran adalah **Cloud Run Developer** pada project dan **Service Account User** pada identitas runtime.
- Dengan identitas host Google Cloud, berikan **Cloud Run Invoker** pada identitas yang memanggil model privat. Untuk koneksi OAuth dari browser, dashboard meminta token identitas berumur pendek untuk akun pemanggil melalui IAM Service Account Credentials API. Akun Google yang dihubungkan memerlukan **Service Account OpenID Connect Identity Token Creator** pada akun pemanggil. Akun pemanggil memerlukan **Cloud Run Invoker** pada layanan atau project. [Izin token service account](https://docs.cloud.google.com/iam/docs/service-account-permissions) · [Invokasi layanan privat](https://docs.cloud.google.com/run/docs/authenticating/service-to-service)
- Untuk memilih identitas secara eksplisit, set `CLOUD_RUN_SERVICE_ACCOUNT` (runtime model) dan `CLOUD_RUN_INVOKER_SERVICE_ACCOUNT` (pemanggil lewat OAuth) pada hosting dashboard. Gunakan identitas dengan izin sesuai fungsi masing-masing.

### Deploy dari dashboard

Buka **Server & VM → Model di Google Cloud → Deploy model**. Pilih project dari daftar, cek status API, kemudian pilih region, nama layanan, dan model. Tinjau kapasitas dan persetujuan biaya, lalu buat layanan. Dashboard mencatat deployment di SQLite dan melanjutkan pemantauan setelah restart. Jika dashboard diakses lewat jaringan, aktifkan login melalui `APP_PASSWORD`. Konfigurasi `GCP_FAKE` hanya menyimulasikan kontrol daya VM.

Saat status menjadi **Siap**, klik **Pakai di Chat**. Provider juga tersedia di Arena dan Uji batch. Setiap layanan menjalankan satu model dengan Ollama pada Cloud Run privat, menggunakan 2 vCPU, 4 GiB RAM, dan skala 0–1 instance. Saat instance baru dimulai, runtime mengunduh bobot model kembali. Membuka daftar model menggunakan katalog tersimpan. Chat atau tes koneksi dapat membangunkan instance dan menimbulkan biaya. Untuk menghapus layanan di GCP, pilih **Hapus** pada deployment dan konfirmasikan nama layanan.

Untuk memakai Hugging Face, buka **Provider → Hugging Face → Hubungkan**, masukkan token, lalu pilih **Simpan dan aktifkan**. Di **Chat**, pilih provider Hugging Face dan gunakan tombol **Cari model** di kolom Model. Pencarian ini juga tersedia di **Arena** dan **Uji batch**. Anda dapat mengetik ID model langsung, termasuk sufiks provider bila didukung, misalnya `openai/gpt-oss-20b:groq`.

Provider juga bisa dikonfigurasi lewat `HF_TOKEN` atau `OPENAI_API_KEY` sebelum dashboard dimulai. Untuk provider kustom, gunakan URL dasar yang diakhiri `/v1` dan ID model yang disediakan server tersebut.

Untuk membuat executable Windows, jalankan `cargo build --release --locked --bin llm-dashboard`. Runtime inferensi berjalan pada layanan GCP yang dipilih.

Untuk menjalankan unit test Rust dan pengujian integrasi API, jalankan perintah berikut dari root proyek. Skrip Python 3 menyiapkan data sementara dan menjalankan dashboard serta mock pada port lokal tersendiri.

```sh
cargo test --locked
cargo build --locked --bin llm-dashboard --example mock_llm
python tests/api_smoke.py
```

Uji instalasi dan pembaruan VM dengan `python tests/init_smoke.py`. Pengujian ini menggunakan Bash, direktori sementara, dan simulasi perintah sistem. Jika Docker CLI dengan Compose tersedia, konfigurasi juga diperiksa dengan Compose asli. Di Windows, arahkan variabel `BASH_EXE` ke executable Git Bash.

## Menggunakan dashboard

- **Chat** menyimpan pesan, parameter, dan metrik tiap jawaban. Pilih model yang mendukung masukan gambar sebelum melampirkan gambar.
- **Arena** menjalankan prompt ke beberapa model sekaligus. Pilih pemenang setelah membaca jawabannya.
- **Uji Batch** menjalankan kasus dalam suite dan menampilkan hasil cek otomatis. Anda dapat menilai jawaban dan mengekspor hasil ke CSV.
- **Metrik** menampilkan waktu hingga token pertama (TTFT), latensi, throughput, dan jumlah token. Ketika provider tidak mengirim usage, dashboard menandai estimasinya.
- **Server & VM** menampilkan pemakaian sumber daya dan pengaturan auto-stop. Konfirmasi `STOP` untuk mematikan VM secara manual. Setelah VM mati, buka Starter untuk menghidupkannya kembali.

## Pengembangan dari source dengan Docker Compose

Gunakan Docker Engine dengan Compose v2 atau lebih baru. Salin `.env.example` ke `.env` dan isi `APP_PASSWORD`. Untuk penggunaan lokal, biarkan nilai domain serta cookie sesuai contoh, lalu jalankan dari root proyek.

```sh
docker compose up -d --build
docker compose ps
```

Kunjungi [dashboard melalui Caddy](http://localhost). Caddy meneruskan permintaan ke port 8080 internal. Dalam Compose, `TRUST_PROXY=true` memungkinkan aplikasi menggunakan IP klien yang diteruskan Caddy untuk batas percobaan login. Saat menjalankan binary secara langsung, nilai bawaannya `false`.

| Jenis backend | Pengaturan dan perintah |
| --- | --- |
| Provider eksternal | Isi token provider, lalu jalankan Compose biasa. |
| vLLM di GPU NVIDIA | Pastikan `nvidia-smi -L` berhasil dan Docker memiliki NVIDIA Container Toolkit. Pilih `VLLM_MODEL` dan jalankan `docker compose -f docker-compose.yml -f docker-compose.gpu.yml up -d --build`. Lihat proses unduh dan pemuatan model dengan `docker compose -f docker-compose.yml -f docker-compose.gpu.yml logs -f vllm`. |

Pada GPU, pilih tag `VLLM_IMAGE` yang cocok dengan versi driver CUDA dan kapasitas GPU. Override menyetel FP16 dan membatasi panjang konteks lewat `VLLM_MAX_MODEL_LEN`. Cache model menggunakan volume tersendiri. [Dokumentasi image vLLM](https://docs.vllm.ai/en/stable/deployment/docker/)

Data dashboard ada pada volume `llm-dashboard_dashboard-data` atau direktori `DATA_DIR` (default `./data`) untuk binary lokal. Untuk mencadangkan SQLite beserta kunci sesi, hentikan aplikasi, salin seluruh isi volume atau direktori data, lalu hidupkan aplikasi kembali. Simpan cadangan dengan akses terbatas karena data dapat mencakup pesan dan kredensial provider.

## Opsional — Buat VM Compute Engine dan Starter

Gunakan Bash dengan Google Cloud CLI, project yang sudah memiliki billing, dan akun operator dengan izin membuat VM, IP eksternal, firewall, service account, dan custom role. Siapkan domain yang DNS-nya dapat Anda ubah. Skrip membuat resource berbayar saat Anda menjalankannya.

### 1. Buat VM dan IP statis

```sh
export GCP_PROJECT=project-anda
export GCP_INSTANCE=llm-dashboard-vm
export GCP_ZONE=asia-southeast2-a
bash deploy/gcp/create-vm.sh cpu
```

Pilihan `cpu` menggunakan `e2-standard-4` dengan Debian. Untuk GPU, cek kuota akselerator proyek/region dan pilih keluarga Deep Learning VM CUDA yang masih aktif, lalu buat **satu** VM dengan profil yang sesuai.

```sh
gcloud compute images list --project=deeplearning-platform-release \
  --filter='family~common-cu AND status=READY' --format='table(family,name)'
export GCP_GPU_IMAGE_FAMILY=keluarga-image-yang-dipilih
# T4 di Jakarta
export GCP_ZONE=asia-southeast2-a
bash deploy/gcp/create-vm.sh t4
# Atau pilih l4 dengan GCP_ZONE=asia-southeast1-a untuk G2 di Singapura.
```

Profil T4 menggunakan `n1-standard-8` dengan satu T4. Profil L4 menggunakan `g2-standard-8`. Ketersediaan kapasitas bergantung pada zona. Untuk VPC khusus, berikan `GCP_NETWORK` dan `GCP_SUBNET`. Subnet harus berada di region yang sama dengan zona. [Lokasi GPU Compute Engine](https://docs.cloud.google.com/compute/docs/regions-zones/gpu-regions-zones)

Buat DNS **A** dari domain dashboard ke IP statis yang dicetak skrip. Firewall menyiapkan port 80 dan 443 untuk Caddy pada VM bertag aplikasi. Siapkan akses SSH operator sesuai kebijakan jaringan proyek.

**Izin service account.** Peran kustom `vmPowerOperator` memuat `compute.instances.get`, `compute.instances.start`, dan `compute.instances.stop`. Skrip mengikatnya langsung pada instance yang dipilih. VM menggunakan scope `cloud-platform` dan memperoleh token singkat dari metadata server. Starter menggunakan service account terpisah dengan binding pada instance yang sama. [Binding IAM instance](https://docs.cloud.google.com/sdk/gcloud/reference/compute/instances/add-iam-policy-binding)

### 2. Pasang dashboard di VM

Masuk ke VM melalui SSH dan ikuti [pemasangan pertama](#pemasangan-pertama). Untuk memakai Starter, pilih domain HTTPS. Jika ingin mengaktifkan kontrol daya setelah pengaturan IAM selesai, atur `GCP_ENABLE_POWER=true` di `.env` dan jalankan ulang `bash init.sh`. Peran `vmPowerOperator` hanya mengatur daya VM. Izin deployment Cloud Run perlu diatur terpisah.

Untuk profil GPU dengan vLLM, gunakan direktori source lengkap dan jalankan `bash deploy/gcp/setup-vm.sh gpu` setelah konfigurasi tersedia. Mode ini memerlukan driver NVIDIA aktif pada host dan memasang Container Toolkit bila diperlukan. Gunakan perintah profil GPU yang sama untuk pembaruan. [Docker Engine](https://docs.docker.com/engine/install/debian/) · [NVIDIA Container Toolkit](https://docs.nvidia.com/datacenter/cloud-native/container-toolkit/latest/install-guide.html)

### 3. Deploy Starter di Cloud Run

Kembali ke terminal operator dengan `GCP_PROJECT`, `GCP_ZONE`, dan `GCP_INSTANCE` yang sama. Untuk source deployment, akun build proyek perlu peran `roles/run.builder`. Operator juga memerlukan izin deploy, bertindak sebagai service account, mengatur akses secret, dan mengizinkan akses publik ke layanan. [Prasyarat Cloud Run source deployment](https://docs.cloud.google.com/run/docs/deploying-source-code)

```sh
export DASHBOARD_URL=https://llm.example.org
bash deploy/gcp/deploy-starter.sh
```

Pada pemasangan pertama, masukkan kata sandi Starter saat diminta. Skrip menyimpannya di Secret Manager dan memasang nomor versi aktif pada revisi Cloud Run. Setel `STARTER_URL` pada `.env` di VM dengan URL layanan hasil deploy, kemudian jalankan kembali `setup-vm.sh` dengan mode semula. [Secret Manager di Cloud Run](https://docs.cloud.google.com/run/docs/configuring/services/secrets)

Starter tetap dapat diakses saat VM berhenti. Masuk, pilih **Hidupkan VM**, dan tunggu **Buka dashboard**. Tautan muncul setelah Compute Engine berstatus `RUNNING` dan Starter berhasil membaca `/api/health` melalui domain dashboard. Status diperbarui setiap enam detik selama halaman terbuka. Untuk fallback lewat CLI gunakan `bash deploy/gcp/vm-power.sh status`, `start`, atau `stop`.

Anda juga dapat menjajal Starter tanpa GCP. Jalankan dashboard lokal terlebih dahulu, lalu pada terminal Bash terpisah jalankan perintah berikut dan buka [Starter lokal](http://127.0.0.1:8081).

```sh
GCP_FAKE=1 PORT=8081 STARTER_PASSWORD='uji-lokal' DASHBOARD_URL=http://127.0.0.1:8080 \
  cargo run --locked --manifest-path starter/Cargo.toml
```

Simulasi Starter menyimpan status VM dalam prosesnya sendiri. Tombol daya mengubah status simulasi. Pemeriksaan kesehatan tetap menghubungi dashboard lokal.

Bila memerlukan jadwal tetap, buat *instance schedule* di region VM, tentukan zona waktu (misalnya `Asia/Jakarta`), lalu pasang kebijakan pada instance. Compute Engine Service Agent memerlukan izin start dan stop untuk menjalankan jadwal. Pengaturan ini terpisah dari auto-stop berdasarkan aktivitas dashboard. [Jadwal VM Compute Engine](https://docs.cloud.google.com/compute/docs/instances/schedule-instance-start-stop)
