# PROGRESS — LLM Test Dashboard (Rust + GCP)

Dashboard, mock OpenAI-compatible, dan Starter Cloud Run sudah dapat dikompilasi. Panduan penggunaan dan deployment tersedia di [README.md](README.md).

## Kebutuhan
- Dashboard chat lengkap untuk menguji model LLM (Hugging Face, dll), deploy di **IaaS GCP (Compute Engine)**.
- **Dark mode & light mode** dengan tombol ganti tema (ikut tema sistem secara default).
- **Matikan/hidupkan VM GCP**: stop dari dashboard (manual + auto-stop saat idle);
  start lewat halaman **Starter** di Cloud Run (karena dashboard ikut mati saat VM stop).
- Backend **Rust**. Frontend HTML/CSS/JS biasa (tanpa build step), di-embed ke binary via `rust-embed`.

## Keputusan desain
- Semua backend model diakses lewat **API OpenAI-compatible** (`/v1/chat/completions`, `/v1/models`):
  - Hugging Face Inference Providers: `https://router.huggingface.co/v1` + `HF_TOKEN`
    (pilih provider dengan sufiks model, mis. `openai/gpt-oss-20b:groq`).
  - vLLM: image `vllm/vllm-openai:latest`, arg `--model <repo>`, `--ipc=host`, mount cache HF.
  - Halaman Server & VM membuat layanan Cloud Run privat untuk inferensi Ollama. Dashboard mendaftarkan model ketika layanan siap. OpenAI/Groq/OpenRouter juga dapat digunakan melalui provider kustom.
- API key tidak pernah dikirim ke browser (`Provider::public()` hanya kirim `has_key` + `key_hint`).
- Metrik per run disimpan di SQLite: TTFT, latensi, prompt/completion tokens, tok/s (setelah token pertama),
  status ok/error/aborted. Kalau server tidak kirim `usage`, token diestimasi dari jumlah chunk (`usage_estimated`).
- `stream_options.include_usage` dikirim; kalau server menolak (400/422), diulang tanpa itu dan provider ditandai.
- Reasoning model: dukung `delta.reasoning_content` / `delta.reasoning`, dan tag `<think>` (frontend).
- Login satu password (`APP_PASSWORD`), cookie HMAC-SHA256, rate-limit 10 gagal / 10 menit per IP.
- Kontrol VM: metadata server GCE → project/zone/nama + token service account →
  `POST compute/v1/.../instances/{nama}/stop`. Mode simulasi lokal: `GCP_FAKE=1`.

## Implementasi

- `src/api.rs` dan `src/api/` menghubungkan chat streaming, percakapan, provider, arena, suite, batch, statistik, serta kontrol VM ke antarmuka HTTP. SQLite menyimpan riwayat dan hasil evaluasi.
- `static/` berisi tujuh halaman berbahasa Indonesia dengan tema sistem, terang, dan gelap. Markdown, sanitasi HTML, dan pewarnaan kode memakai pustaka lokal di `static/vendor/`.
- `examples/mock_llm.rs` menyediakan fixture untuk pengujian integrasi API di database dan proses tersendiri.
- `starter/` berisi aplikasi Rust terpisah untuk memulai atau menghentikan VM dan memeriksa kesiapan dashboard.
- Dockerfile, Caddy, konfigurasi Compose CPU/GPU, dan skrip `deploy/gcp/` tersedia untuk deployment.

## Pengujian lokal

- Uji integrasi HTTP lulus dengan dua proses mock, termasuk pembatalan streaming, fallback untuk provider tanpa `stream_options`, batas login paralel, dan ekspor batch.
- Chat berhasil mengirim prompt ke `mock-reasoner` melalui browser dan memuat kembali jawaban beserta metrik dari SQLite setelah halaman disegarkan.
- Executable rilis Windows x64 lulus uji integrasi dan menyajikan seluruh aset frontend sesuai isi `static/`. Suite bawaan menyelesaikan 16 pasangan kasus dan model, dengan 14 pemeriksaan otomatis lulus serta dua hasil untuk tinjauan manual.
- Pengujian auto-stop dengan ambang idle satu menit mengubah status VM simulasi menjadi `STOPPING` pada pemeriksaan berikutnya. Starter diuji terpisah untuk login, start, pemeriksaan kesiapan, stop, dan logout.

## Verifikasi deployment

Konfigurasi Compose diperiksa untuk CPU dan GPU. Perintah provisioning diuji dengan pengganti lokal untuk gcloud. Pada mesin pengembangan, Docker Engine tidak berjalan. Verifikasi container, provider eksternal, dan pengoperasian VM sungguhan memerlukan lingkungan deployment.
