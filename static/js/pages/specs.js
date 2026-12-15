import { button, el, field, group, heading, httpLink, icon, num, opt } from '../ui.js';
import { estimate, example, loadModel, precisions } from '../infra.js';

const gib = n => num(n, 2) + ' GiB';
const machines = [
  ['g2-standard-8', 'L4', 24, 8, 32],
  ['a2-highgpu-1g', 'A100', 40, 12, 85],
  ['a2-ultragpu-1g', 'A100', 80, 12, 170]
];
const number = (min, max, value, step = 1) =>
  el('input', { type: 'number', required: true, min, max, value, step });
const grid = (...nodes) => el('div', { class: 'form-grid' }, ...nodes);

export function specsPage(view, ctx) {
  const input = el('input', { placeholder: 'pemilik/model atau https://huggingface.co/…',
    'aria-label': 'URL atau ID model Hugging Face', required: true, maxlength: 230,
    autocapitalize: 'none', spellcheck: 'false', autocomplete: 'off' });
  const read = el('button', { type: 'submit', class: 'btn primary' }, icon('search', 16), 'Baca model');
  const error = el('p', { class: 'inline-error', role: 'alert', hidden: true });
  const source = el('div', { class: 'spec-source' });
  const params = number(0.000001, 10000, '', 'any');
  const bits = el('select', {}, precisions.map(p => opt(p.bits, p.label)));
  const tokens = number(1, 10000000, 8192);
  const parallel = number(1, 1024, 1);
  const capacity = number(0.1, 100000, 24, 'any');
  const reserve = number(0, 100, 15, 'any');
  const kvKiB = number(0.001, 1000000, 128, 'any');
  const auto = el('input', { type: 'checkbox' });
  const cacheNote = el('small');
  const tokenHint = el('small');
  const output = el('section', { class: 'panel spec-result', 'aria-live': 'polite' });
  const settings = el('div', { class: 'panel' },
    el('h2', {}, 'Beban inferensi'),
    grid(field('Parameter total (miliar)', params), field('Presisi bobot', bits)),
    grid(field('Konteks per sesi', tokens, tokenHint), field('Sesi paralel', parallel)),
    grid(field('VRAM tersedia (GiB)', capacity), field('Cadangan runtime (%)', reserve)),
    el('label', { class: 'check' }, auto, 'Hitung cache KV dari konfigurasi model'),
    cacheNote, field('Cache KV per token (KiB)', kvKiB));
  const workspace = el('div', { class: 'spec-grid' }, settings, output);
  const lookup = el('form', { class: 'spec-lookup' }, input, read);
  const demo = button('Contoh Gemma 4', 'play', () => select(example, 'Contoh tersimpan'), 'small');
  const manual = button('Input manual', 'edit', () => {
    select({}, 'Input manual');
    params.focus();
  }, 'small');
  view.replaceChildren(
    heading('Cek spek minimum', 'Perkirakan kebutuhan inferensi teks sebelum membuat VM atau layanan baru.'),
    el('section', { class: 'panel spec-model' },
      el('div', { class: 'section-head' }, el('h2', {}, 'Model Hugging Face'), group(demo, manual)),
      lookup, error, source),
    workspace,
    el('details', { class: 'spec-method' },
      el('summary', {}, 'Cara hitung dan batas estimasi'),
      el('p', {}, 'Bobot memakai seluruh parameter, termasuk semua expert MoE. FP32 dan FP16 memakai 4 dan 2 byte per parameter. Estimasi 8 dan 4 bit memakai 1,1 dan 0,6 byte termasuk metadata kuantisasi. Pastikan format tersedia dan didukung GPU.'),
      el('p', {}, 'Cache KV 16 bit = 2 × 2 byte × head KV × dimensi head × token × layer × sesi. Layer lokal dibatasi sliding window. Mesin inferensi yang menyimpan konteks penuh dapat memakai lebih banyak memori. Isi nilai manual untuk arsitektur lain.'),
      el('p', {}, 'Cadangan dihitung dari bobot dan cache, minimal 1 GiB. RAM CPU mencakup tambahan 2 GiB untuk OS. Disk mencakup satu salinan bobot dan 20 GiB untuk sistem. Tambahkan ruang bila mengunduh bobot asli sebelum kuantisasi.'),
      el('p', {}, 'Angka ini untuk perencanaan satu GPU tanpa offload. Uji runtime dan beban nyata sebelum deployment. Estimasi tidak mencakup pelatihan, input gambar, kecepatan, kuota, atau ketersediaan zona. ',
        httpLink('https://docs.cloud.google.com/compute/docs/accelerator-optimized-machines', 'Spesifikasi VM Google Cloud'))));
  let profile, request;

  function select(next, label) {
    request?.abort();
    read.disabled = false;
    error.hidden = true;
    workspace.hidden = false;
    profile = next;
    input.value = next.id || '';
    params.value = next.params ?? '';
    auto.disabled = !next.cache;
    auto.checked = !!next.cache;
    tokens.value = Math.min(8192, next.limit || Infinity);
    tokenHint.textContent = next.limit ? 'Maks. ' + num(next.limit) + ' token' : 'Input + output (token)';
    source.replaceChildren(...[
      el('span', { class: 'pill' }, label),
      next.id ? httpLink('https://huggingface.co/' + next.id, next.id) : 'Masukkan jumlah parameter model.',
      next.moe ? 'MoE · semua expert dimuat' : null,
      next.id && !next.params ? el('strong', {}, next.packed
        ? 'Bobot sudah terkuantisasi. Isi jumlah parameter model asli.'
        : 'Jumlah parameter tidak tersedia. Isi secara manual.') : null
    ].filter(Boolean));
    render();
  }
  function resetLookup() {
    request?.abort();
    read.disabled = false;
    workspace.hidden = true;
    error.hidden = true;
    source.replaceChildren('Klik Baca model untuk mengambil metadata publik. Bobot model tidak diunduh.');
  }
  input.oninput = resetLookup;
  lookup.onsubmit = async event => {
    event.preventDefault();
    resetLookup();
    request = new AbortController();
    const { signal } = request;
    read.disabled = true;
    source.replaceChildren('Membaca metadata Hugging Face…');
    try {
      const data = await loadModel(input.value, signal);
      if (!signal.aborted) select(data, 'Hugging Face');
    } catch (e) {
      if (signal.aborted) return;
      error.textContent = e.message;
      error.hidden = false;
      source.replaceChildren();
      read.disabled = false;
    }
  };
  ctx.signal.addEventListener('abort', () => request?.abort(), { once: true });
  settings.oninput = render;
  function render() {
    kvKiB.parentElement.hidden = auto.checked;
    cacheNote.textContent = auto.checked
      ? 'KV 16 bit · ' + (profile.cache.sliding ? 'window ' + num(profile.cache.window) + ' token' : 'konteks penuh')
      : 'Nilai manual untuk seluruh layer per sesi. 128 KiB hanya contoh, sesuaikan dengan model Anda.';
    const options = {
      params: params.valueAsNumber, bits: Number(bits.value), tokens: tokens.valueAsNumber,
      parallel: parallel.valueAsNumber, capacity: capacity.valueAsNumber, reserve: reserve.valueAsNumber,
      limit: profile.limit, cache: auto.checked ? profile.cache : null, kvKiB: kvKiB.valueAsNumber
    };
    if (!params.value) {
      output.replaceChildren(el('h2', {}, 'Estimasi memori'),
        el('p', { class: 'muted' }, 'Masukkan parameter total dalam miliar. Untuk model 7B, isi 7.'));
      return;
    }
    let result;
    try {
      result = estimate(options);
    } catch (e) {
      output.replaceChildren(el('h2', {}, 'Estimasi memori'), el('p', { class: 'inline-error' }, e.message));
      return;
    }
    const { required, weights, kv, runtime, fits } = result;
    const delta = Math.abs(required - options.capacity);
    const parts = [['Bobot', weights], ['Cache KV', kv], ['Runtime', runtime]];
    const match = machines.find(([, , gb]) => gb * 1e9 / 1024 ** 3 >= required);
    output.replaceChildren(
      el('div', { class: 'section-head' }, el('h2', {}, 'Estimasi VRAM'),
        el('span', { class: 'spec-fit' + (fits ? '' : ' short') },
          icon(fits ? 'check' : 'alert', 15), (fits ? 'Cukup · sisa ' : 'Kurang ') + gib(delta))),
      el('div', { class: 'spec-total' }, el('strong', {}, gib(required)), ' / ' + gib(options.capacity)),
      el('div', { class: 'spec-bar', 'aria-hidden': 'true' }, parts.map(([, size]) =>
        el('span', { style: 'flex-grow:' + size }))),
      el('div', { class: 'spec-legend' }, parts.map(([name, size]) =>
        el('div', {}, el('small', {}, name), el('strong', {}, gib(size))))),
      el('hr'),
      grid(el('div', {}, el('small', {}, 'RAM jika CPU saja'), el('h3', {}, gib(result.cpuRam))),
        el('div', {}, el('small', {}, 'Disk VM'), el('h3', {}, gib(result.disk)))),
      el('div', { class: 'spec-machine' },
        el('small', {}, 'Contoh VM dengan VRAM memadai'),
        match ? el('h3', {}, match[0], ' · ', match[1], ' ', match[2], ' GB') : el('h3', {}, 'Di atas profil 80 GB'),
        el('small', {}, match ? match[3] + ' vCPU · RAM ' + match[4] + ' GB · 1 GPU'
          : 'Coba kurangi konteks, sesi, atau presisi.')),
      el('h3', {}, 'Bandingkan presisi'),
      el('div', { class: 'spec-compare' }, precisions.map(p => {
        const alt = estimate({ ...options, bits: p.bits });
        return el('button', { type: 'button', 'aria-pressed': options.bits === p.bits,
          onclick: () => { bits.value = p.bits; render(); bits.focus(); } },
          el('span', {}, p.label), el('strong', {}, gib(alt.required)),
          el('span', { class: alt.fits ? 'muted' : 'inline-error' }, alt.fits ? 'Cukup' : 'Kurang'));
      })));
  }
  select(example, 'Contoh tersimpan');
}
