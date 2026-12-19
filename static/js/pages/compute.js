import { api, el, group, button, field, opt, dialog, idPath, notify, httpLink } from '../ui.js';
import { clearCatalog } from '../models.js';
import { gpuQuotaDialog, quotaWarning } from './gpu-quota.js';

const route = '/cloud/vms';
const stages = {
  authorizing: 'Sinkronisasi Hugging Face',
  creating: 'Membuat VM', drivers: 'Menyiapkan driver GPU', installing: 'Memasang dependensi', downloading: 'Mengunduh model',
  starting: 'Menjalankan inferensi', ready: 'Siap', stopping: 'Mematikan VM', stopped: 'Mati',
  checking: 'Memeriksa koneksi', deleting: 'Menghapus VM', failed: 'Gagal'
};
const steps = ['creating', 'drivers', 'installing', 'authorizing', 'downloading', 'starting', 'ready'];
const labels = { start: 'Nyalakan', stop: 'Matikan', delete: 'Hapus VM', retry: 'Coba lagi' };
const tasks = { chat: 'Chat teks', vision: 'Chat multimodal', speech: 'Transkripsi suara',
  seq2seq: 'Generasi teks', classification: 'Klasifikasi teks', 'image-classification': 'Klasifikasi gambar', embedding: 'Embedding teks' };

const inRegion = (c, region) => c.zones.some(zone => zone.startsWith(region + '-'));
const choices = (data, mode) => data.options.filter(c =>
  mode === 'auto' || (mode === 'gpu' ? !!c.gpu : !c.gpu));

export function recommend(data, mode = 'auto', region = '') {
  const available = choices(data, mode).filter(c => !region || inRegion(c, region));
  if (mode === 'cpu') {
    // The planner already filters by RAM. Give larger GGUF models more cores for inference.
    const cores = data.weights <= 1.5 ? 2 : data.weights <= 3 ? 4 : data.weights <= 8 ? 8 : 16;
    return available.find(c => c.cpu >= cores) || available[0];
  }
  const wantGpu = mode === 'gpu' || (mode === 'auto' && (data.format === 'Safetensors' || data.weights > 3));
  // Options are ordered by proximity (Jakarta first) and then by machine size.
  return available.find(c => Boolean(c.gpu) === wantGpu) || available[0];
}

export function needsCpuAlternative(machine, check) {
  return !!machine?.gpu && !check?.quota_error && check?.quota?.remaining === 0;
}

export function modelRuntime(plan) {
  if (plan.format === 'GGUF') return plan.task === 'vision' ? 'llama.cpp' : 'Ollama';
  return ['chat', 'vision', 'speech'].includes(plan.task || 'chat') ? 'vLLM' : 'Transformers';
}

function ggufChatInfo(plan) {
  if (plan.task !== 'vision') return 'GGUF ini hanya menerima teks.';
  const projector = plan.projector ? 'Proyektor gambar · ' + plan.projector + ' · ' : '';
  return projector + 'Tempel gambar di chat dengan Ctrl+V.';
}

export function vmCost(machine, disk, rates) {
  // Offline rates are only used for a local preview without a Cloud Shell project.
  const diskMonth = disk * (rates ? rates.disk : (inRegion(machine, 'us-central1') ? 0.10 : 0.14));
  const hourly = (rates ? rates.compute + rates.gpu + rates.ipv4 : machine.rate + 0.005) + diskMonth / 730;
  return { diskMonth, hourly };
}

export function readyToDeploy(machine, check, access) {
  return (!access || access.allowed === true) && !!check?.rates && (!machine.gpu || check.quota?.remaining >= 1);
}

export function computeModels(ctx, inventoryChanged = () => {}) {
  const { signal } = ctx;
  const rows = el('div', { class: 'cloud-deployments' });
  const info = el('p', { class: 'muted' }, 'Memeriksa akun Cloud Shell…');
  const error = el('p', { class: 'inline-error', role: 'alert' });
  const create = button('Buat VM & deploy model', 'plus', open, 'primary');
  create.disabled = true;
  const section = el('section', { class: 'panel cloud-panel' },
    el('div', { class: 'section-head' }, el('div', {}, el('h2', {}, 'Model di Compute Engine'), info),
      group(button('Segarkan VM model', 'refresh', refresh, 'icon-only'), create)), error, rows);
  let catalog, timer, version = 0, signature;
  signal.addEventListener('abort', () => clearTimeout(timer), { once: true });
  const isBusy = r => !['ready', 'failed', 'stopped'].includes(r.status);
  function render(data) {
    catalog = data;
    create.disabled = false;
    info.textContent = data.project ? data.project + ' · ' + data.account + ' · CPU dan GPU melalui IAP'
      : 'Coba rekomendasi CPU dan GPU. Pembuatan VM hanya tersedia di Cloud Shell.';
    const next = data.deployments.map(r => r.id + '/' + r.status).join(',');
    if (signature !== undefined && next !== signature) {
      clearCatalog();
      ctx.fetchProviders().catch(() => {});
      inventoryChanged();
    }
    signature = next;
    rows.replaceChildren(...data.deployments.map(card));
  }
  async function refresh() {
    const ticket = ++version;
    clearTimeout(timer);
    try {
      const data = await api(route, { signal });
      if (signal.aborted || version !== ticket) return;
      error.textContent = '';
      render(data);
    } catch (e) {
      if (!signal.aborted && version === ticket) error.textContent = e.message;
    } finally {
      if (!signal.aborted && version === ticket)
        timer = setTimeout(refresh, catalog?.deployments.some(isBusy) ? 3000 : 30000);
    }
  }
  function card(row) {
    const actions = group();
    const control = (action, kind = '') => button(labels[action], null, () => confirm(row, action), 'small ' + kind);
    if (row.status !== 'deleting') {
      if (row.status === 'ready' || (row.status === 'stopped' && row.task !== 'speech')) actions.append(
        el('a', { class: 'btn small primary', href: '#instances/' + idPath(row.id) + (row.task === 'speech' ? '/transcribe' : '/chat') },
          row.task === 'speech' ? 'Transkripsi suara' : row.status === 'ready' ? 'Buka Chat' : 'Riwayat chat'));
      if (row.status === 'failed') actions.append(control('retry'));
      if (row.status === 'stopped') actions.append(control('start'));
      else if (row.provisioned && row.status !== 'stopping') actions.append(control('stop'));
      actions.append(control('delete', 'danger'));
    }
    const step = steps.indexOf(row.status);
    return el('article', { class: 'cloud-row' },
      el('div', { class: 'section-head' }, el('h3', {}, row.name),
        el('span', { class: 'pill' + (row.status === 'ready' ? ' live' : '') }, stages[row.status] || row.status)),
      el('p', { class: 'cloud-where' }, row.project, ' · ', row.zone, ' · ', row.machine, ' · ', row.disk + ' GB'),
      el('p', {}, row.model),
      row.task === 'vision' ? el('small', {}, 'Chat multimodal · Teks dan gambar') : null,
      step >= 0 && step < steps.length - 1 ? el('progress', { max: steps.length, value: step + 1, 'aria-label': stages[row.status] }) : null,
      row.message ? el('p', { class: row.status === 'failed' ? 'inline-error' : 'muted' }, row.message) : null,
      row.status === 'failed' && row.provisioned ? el('p', { class: 'muted' },
        'VM mungkin masih dikenai biaya. Matikan lalu nyalakan kembali untuk mengulang instalasi, atau hapus jika selesai.') : null,
      actions);
  }
  function confirm(row, action) {
    const deleting = action === 'delete';
    const input = el('input', { required: true, autocomplete: 'off' });
    const go = el('button', { type: 'submit', class: 'btn ' + (deleting ? 'danger' : 'primary'), disabled: deleting }, labels[action]);
    input.oninput = () => { go.disabled = input.value !== row.name; };
    const form = el('form', { class: 'stack' },
      el('p', {}, row.project, ' · ', row.zone, ' · ', row.machine),
      el('p', {}, deleting ? 'VM, disk boot, aturan IAP khusus, dan koneksi model akan dihapus permanen.'
        : action === 'stop' ? 'Model berhenti merespons. Biaya penyimpanan disk tetap berjalan.'
        : 'VM yang berjalan dikenai biaya komputasi, disk, dan jaringan.'),
      deleting ? field('Ketik ' + row.name + ' untuk menghapus', input) : null, group(go));
    const modal = dialog(labels[action] + ' · ' + row.name, form);
    form.onsubmit = async event => {
      event.preventDefault();
      if (go.disabled || (deleting && input.value !== row.name)) return;
      go.disabled = input.disabled = true;
      try {
        await api(route + '/' + idPath(row.id) + '/' + action,
          { method: 'POST', body: { confirm: true, name: row.name }, signal });
        modal.close();
        await refresh();
      } catch (err) { if (!signal.aborted) notify(err.message, true); }
      finally { go.disabled = input.disabled = false; }
    };
  }
  function open() {
    const { project, account, models, regions } = catalog;
    const name = el('input', { required: true, maxlength: 63, value: 'llm-' + Date.now().toString(36),
      pattern: '[a-z]([a-z0-9\\-]{0,61}[a-z0-9])?', autocapitalize: 'none', spellcheck: 'false' });
    const link = el('input', { type: 'text', autocomplete: 'off', spellcheck: 'false', autocapitalize: 'none',
      placeholder: 'https://huggingface.co/Qwen/Qwen2.5-1.5B-Instruct', maxlength: 370 });
    const preset = el('select', {}, models.map(m => opt(m.id, m.id.split('/')[1].replace('-Instruct-GGUF', ' · GGUF'))),
      opt('', 'Link sendiri'));
    const mode = el('select', {}, opt('auto', 'Otomatis'), opt('gpu', 'GPU NVIDIA'), opt('cpu', 'CPU hemat'));
    const region = el('select'), zone = el('select'), machine = el('select');
    const disk = el('input', { type: 'number', max: 200, required: true });
    const plan = el('div', { class: 'vm-estimate', 'aria-live': 'polite' });
    const alternative = el('section', { class: 'vm-cpu', hidden: true, 'aria-live': 'polite' });
    const hub = el('div', { class: 'vm-hub', hidden: true, 'aria-live': 'polite' });
    const consent = el('input', { type: 'checkbox', required: true });
    const submit = el('button', { class: 'btn primary', type: 'submit', disabled: true }, 'Buat VM dan deploy');
    const advanced = el('details', { class: 'vm-advanced' }, el('summary', {}, 'Sesuaikan mesin, zona, dan disk'),
      field('Mesin', machine), el('div', { class: 'form-grid' }, field('Zona', zone), field('Disk boot (GB)', disk)));
    const form = el('form', { class: 'stack vm-form' },
      el('p', { class: 'muted' }, project ? project + ' · ' + account : 'Pratinjau biaya. Deploy tersedia saat dashboard berjalan di Cloud Shell.'),
      field('Link atau ID model Hugging Face', link, 'Tempel link model publik, gated, atau file GGUF.'),
      hub,
      el('div', { class: 'form-grid' }, field('Pilihan cepat', preset), field('Akselerasi', mode)),
      el('div', { class: 'form-grid' }, field('Nama VM', name), field('Region', region)),
      plan, alternative, advanced,
      project ? el('label', { class: 'check cloud-consent' }, consent,
        el('span', {}, 'Saya menyetujui biaya VM dan disk, aktivasi Compute Engine dan IAP serta firewall khusus IAP di jaringan default. Menutup dashboard tidak mematikan VM.')) : null,
      project ? group(submit) : null);
    const modal = dialog('Buat VM Compute Engine', form);
    modal.classList.add('vm-dialog');
    let saving = false, data, current, source, pending, request, check, checking, original;
    function cancel() {
      clearTimeout(pending);
      request?.abort();
      checking?.abort();
      check = null;
      alternative.hidden = true;
    }
    modal.addEventListener('close', cancel, { once: true });
    signal.addEventListener('abort', () => modal.close(), { once: true });
    function reset() {
      consent.checked = false;
      submit.disabled = true;
    }
    function renderHub() {
      const access = data.access;
      if (!access) return;
      hub.hidden = false;
      const token = el('input', { type: 'password', autocomplete: 'new-password', spellcheck: 'false',
        maxlength: 256, placeholder: 'hf_…', 'aria-label': 'Token baca Hugging Face' });
      const status = el('p', { class: 'inline-error', role: 'alert' });
      const save = button('Hubungkan & periksa', 'check', () => sync(false), 'small primary');
      const editor = el('div', { class: 'stack', hidden: access.allowed },
        field('Token baca Hugging Face', token, 'Gunakan token Read atau fine-grained dengan izin baca model ini. Token disimpan terenkripsi untuk pengguna dashboard ini.'),
        group(save, httpLink('https://huggingface.co/settings/tokens', 'Buat token')), status);
      const actions = group(button('Cek ulang akses', 'refresh', () => lookup(0), 'small'));
      if (access.allowed) actions.append(button('Ganti token', null, () => {
        editor.hidden = !editor.hidden;
        if (!editor.hidden) token.focus();
      }, 'small'));
      if (access.saved) actions.append(button('Hapus token Hub', null, () => {
        actions.replaceChildren(el('span', {}, 'Hapus token Hub dari dashboard? Token Provider tetap tersimpan.'),
          button('Ya, hapus', null, () => sync(true), 'small danger'), button('Batal', null, renderHub, 'small'));
      }, 'small'));
      const identity = access.account ? ' · @' + access.account + (access.saved ? '' : ' (Provider)') : '';
      hub.replaceChildren(el('strong', {}, 'Model gated' + identity),
        el('p', {}, access.message),
        access.allowed ? el('small', {}, 'Biarkan dashboard berjalan sampai unduhan dimulai.') :
          el('p', {}, httpLink('https://huggingface.co/' + data.repo, 'Minta akses atau setujui lisensi'),
            ' di Hugging Face dengan akun yang sama. Setelah disetujui, cek ulang akses.'),
        editor, actions);
      const controller = request;
      token.onkeydown = e => { if (e.key === 'Enter') { e.preventDefault(); save.click(); } };
      async function sync(remove) {
        if (!remove && !token.value.trim()) { status.textContent = 'Masukkan token baca terlebih dahulu.'; return; }
        if (!window.isSecureContext) { notify('Buka dashboard melalui HTTPS atau localhost.', true); return; }
        reset();
        const controls = [...hub.querySelectorAll('button,input')];
        controls.forEach(c => { c.disabled = true; });
        status.textContent = '';
        save.textContent = 'Memeriksa…';
        try {
          await api('/cloud/hf-hub', { ...(remove ? { method: 'DELETE' } :
            { method: 'POST', body: { token: token.value.trim() } }), signal: controller.signal });
          if (!controller.signal.aborted) lookup(0);
        } catch (err) {
          if (controller.signal.aborted) return;
          if (remove) notify(err.message, true);
          else status.textContent = err.message;
        } finally {
          token.value = '';
          controls.forEach(c => { c.disabled = false; });
          save.textContent = 'Hubungkan & periksa';
        }
      }
    }
    function useCpu(gguf, cpu, cpuZone) {
      original ??= { link: link.value, preset: preset.value, mode: mode.value, region: region.value,
        machine: current.machine, zone: zone.value, disk: disk.valueAsNumber, repo: data.repo };
      if (data.format !== 'GGUF') {
        preset.value = '';
        link.value = 'https://huggingface.co/' + gguf.repo + '/blob/main/' + gguf.file;
      }
      mode.value = 'cpu';
      lookup(0, { region: region.value, machine: cpu.machine, zone: cpuZone }, gguf);
    }

    function restoreGpu() {
      const previous = original;
      original = null;
      link.value = previous.link;
      preset.value = previous.preset;
      mode.value = previous.mode;
      lookup(0, previous);
    }

    async function showCpuAlternative(signal) {
      alternative.hidden = false;
      alternative.replaceChildren(el('strong', {}, 'Alternatif CPU'));
      if (data.access && !data.access.allowed) {
        alternative.append(el('p', {}, 'Verifikasi akses model di Hugging Face untuk mencari GGUF.'));
        return;
      }
      if (data.format !== 'GGUF' && !['chat', 'vision'].includes(data.task)) {
        alternative.append(el('p', {}, 'GGUF di CPU hanya tersedia untuk model chat. Pilih model lain atau periksa kuota GPU.'));
        return;
      }
      const status = el('p', { role: 'status' }, 'Mencari versi GGUF dari ' + data.repo + ' di Hugging Face…');
      alternative.append(status);
      const options = { method: 'POST', signal };
      try {
        const gguf = data.format === 'GGUF' ? data :
          await api('/cloud/vm-gguf', { ...options, body: { model: source } });
        if (signal.aborted) return;
        const cpu = recommend(gguf, 'cpu', region.value);
        if (!cpu || gguf.format !== 'GGUF') throw new Error('Belum ada mesin CPU yang cocok untuk GGUF ini di region pilihan.');
        const cpuZone = cpu.zones.includes(zone.value) ? zone.value : cpu.zones[0];
        const price = el('small', {}, 'Memeriksa harga CPU di GCP…');
        status.replaceWith(
          el('p', {}, httpLink('https://huggingface.co/' + gguf.repo, gguf.repo), ' · ', gguf.file),
          el('p', {}, modelRuntime(gguf), ' · ', gguf.task === 'vision' ? 'Chat multimodal · 4.096 token' : 'Chat teks · 2.048 token'),
          el('small', {}, ggufChatInfo(gguf)),
          el('p', {}, cpu.machine + ' · ' + cpu.cpu + ' vCPU · ' + cpu.ram + ' GiB RAM · ' + cpu.disk + ' GB disk'),
          el('small', {}, cpuZone + ' · Bobot total ≈ ' + gguf.weights.toFixed(2) + ' GiB · RAM minimum ≈ ' + gguf.ram + ' GiB'),
          price,
          el('small', {}, 'Respons di CPU bisa lebih lambat.'),
          ...(gguf.access && !gguf.access.allowed ? [el('p', {}, 'Versi ini memerlukan izin Hugging Face sebelum deploy.')] : []),
          button('Gunakan GGUF di CPU', 'server', () => useCpu(gguf, cpu, cpuZone), 'primary small')
        );
        const rates = await api('/cloud/vm-check', {
          ...options, body: { project, machine: cpu.machine, zone: cpuZone }
        }).then(res => res.rates).catch(() => null);
        if (signal.aborted) return;
        price.textContent = rates ? 'Estimasi GCP · US$' + vmCost(cpu, cpu.disk, rates).hourly.toFixed(3) + '/jam' :
          'Harga CPU belum tersedia. Periksa kembali Cloud Billing API sebelum deploy.';
      } catch (err) {
        if (signal.aborted) return;
        status.textContent = err.message;
        alternative.append(button('Cari ulang GGUF', 'refresh', () => showCpuAlternative(signal), 'small'));
      }
    }

    async function checkCloud(enable = false) {
      checking?.abort();
      alternative.hidden = true;
      check = null;
      reset();
      display();
      if (!project || !current) return;
      const controller = checking = new AbortController();
      const options = { method: 'POST', signal: controller.signal };
      const body = { project, machine: current.machine, zone: zone.value };
      try {
        if (enable) {
          plan.querySelector('.vm-check').textContent = 'Mengaktifkan API lalu memeriksa ulang…';
          await api('/cloud/vm-check/enable', { ...options, body: { project, confirm: true } });
        }
        const result = await api('/cloud/vm-check', { ...options, body });
        if (!controller.signal.aborted) check = result;
      } catch (err) {
        if (!controller.signal.aborted) check = { error: err.message };
      }
      if (controller.signal.aborted) return;
      display();
      if (needsCpuAlternative(current, check)) await showCpuAlternative(controller.signal);
    }
    function renderCheck(cost) {
      const result = el('div', { class: 'vm-check' });
      if (project && !check) {
        result.textContent = current.gpu ? 'Memeriksa harga dan kuota GPU di GCP…' : 'Mengambil harga dari GCP…';
        return result;
      }
      if (cost) {
        result.append(
          el('small', {}, project ? 'Harga publik Google Cloud · ' + new Date(check.checked_at * 1000).toLocaleTimeString('id-ID')
            : 'Simulasi tarif lokal · Harga GCP dan kuota tersedia di Cloud Shell'),
          el('div', { class: 'vm-prices' }, [['Jam', cost.hourly, 3], ['24 jam', cost.hourly * 24, 2], ['730 jam', cost.hourly * 730, 2]]
            .map(([unit, value, digits]) => el('div', {}, el('small', {}, unit), el('strong', {}, 'US$' + value.toFixed(digits))))),
          el('small', {}, 'Perkiraan termasuk mesin, IPv4 dan disk. Disk saat mati ≈ US$' + cost.diskMonth.toFixed(2) +
            '/bulan. Di luar transfer data, diskon dan pajak.'));
      }
      if (!project) return result;
      const error = message => result.append(el('p', { class: 'inline-error' }, message));
      if (check.error) error(check.error);
      if (check.price_error) error('Harga belum tersedia. ' + check.price_error);
      if (check.quota_error) error('Kuota GPU belum terverifikasi. ' + check.quota_error);
      if (current.gpu && check.quota) {
        const { regional, global, remaining } = check.quota;
        const line = q => q.remaining + ' tersisa dari ' + q.limit + ' · ' + q.usage + ' terpakai';
        result.append(el('div', { class: 'vm-quota' },
          el('strong', {}, 'Kuota ' + current.gpu + ' · ' + remaining + ' tersedia'),
          el('small', {}, region.value + ' · ' + line(regional)),
          el('small', {}, 'Semua region · ' + line(global))));
        if (remaining < 1) error(quotaWarning(check.quota));
        else result.append(el('small', {}, 'Kuota cukup untuk 1 GPU. Kapasitas zona dapat berubah.'));
      }
      const actions = group(button('Periksa lagi', 'refresh', () => checkCloud(), 'small'));
      if (check.can_enable) actions.append(button('Aktifkan API harga dan kuota', 'plus', () => {
        actions.replaceChildren(
          el('p', {}, 'Aktifkan Cloud Billing API dan Compute Engine API untuk ' + project + '? Langkah ini tidak membuat VM.'),
          button('Ya, aktifkan API', 'check', () => checkCloud(true), 'small primary'),
          button('Batal', null, display, 'small'));
      }, 'small'));
      if (current.gpu) {
        const needed = check.quota?.remaining < 1;
        actions.append(button(needed ? 'Ajukan kenaikan kuota' : 'Status pengajuan', needed ? 'plus' : 'clock',
          () => gpuQuotaDialog({
            project, account, machine: current.machine, zone: zone.value, region: region.value, gpu: current.gpu,
            model: data.model || data.repo, task: tasks[data.task || 'chat'], vram: data.vram,
            signal: checking.signal, recheck: () => checkCloud()
          }), needed ? 'small primary' : 'small'));
      }
      result.append(actions);
      return result;
    }
    function display() {
      if (!data || !current) return;
      const size = disk.valueAsNumber;
      const valid = disk.checkValidity();
      const cost = project && !check?.rates ? null : vmCost(current, valid ? size : current.disk, check?.rates);
      consent.disabled = saving || !readyToDeploy(current, check, data.access);
      submit.disabled = !project || consent.disabled || !consent.checked || !valid;
      const gpu = current.gpu ? current.gpu + ' · ' + current.vram + ' GiB VRAM' : 'CPU';
      const runtime = modelRuntime(data);
      plan.replaceChildren(
        ...(original ? [group(el('small', {}, 'Model awal · ' + original.repo),
          button('Kembali ke pilihan GPU', null, restoreGpu, 'small'))] : []),
        el('div', { class: 'section-head' }, el('strong', {}, (current === recommend(data, mode.value, region.value) ? 'Rekomendasi' : 'Pilihan Anda') + ' · ' + gpu),
          el('span', { class: 'pill' }, runtime)),
        el('p', {}, current.machine + ' · ' + current.cpu + ' vCPU · ' + current.ram + ' GiB RAM · ' + (valid ? size : current.disk) + ' GB disk'),
        el('p', {}, zone.value, ' · ', httpLink('https://huggingface.co/' + data.repo, data.repo)),
        el('p', {}, [tasks[data.task || 'chat'], data.architecture || data.pipeline].filter(Boolean).join(' · ')),
        el('p', {}, data.format + ' · Bobot total ≈ ' + data.weights.toFixed(2) + ' GiB · Kebutuhan ≈ ' +
          (current.gpu ? data.vram + ' GiB VRAM' : data.ram + ' GiB RAM') +
          (data.task === 'speech' ? ' · Dikte melalui mikrofon' : data.task === 'vision' ? ' · 4.096 token' :
            runtime === 'Transformers' ? ' · Satu masukan per permintaan' : ' · 2.048 token')),
        ...(data.format === 'GGUF' ? [el('p', {}, data.file), el('small', {}, ggufChatInfo(data))] : []),
        renderCheck(cost),
        ...(valid ? [] : [el('p', { class: 'inline-error' }, 'Pilih disk ' + current.disk + '–200 GB.')]));
    }
    function chooseMachine(preferred) {
      reset();
      current = data.options.find(c => c.machine === machine.value && inRegion(c, region.value));
      zone.replaceChildren(...current.zones.map(z => opt(z, z, z === preferred?.zone)));
      disk.min = current.disk;
      disk.value = preferred?.disk >= current.disk && preferred.disk <= 200 ? preferred.disk : current.disk;
      checkCloud();
    }
    function chooseRegion(preferred) {
      const available = choices(data, mode.value).filter(c => inRegion(c, region.value));
      const pick = available.find(c => c.machine === preferred?.machine) || recommend(data, mode.value, region.value);
      machine.replaceChildren(...available.map(c =>
        opt(c.machine, c.machine + ' · ' + (c.gpu || 'CPU') + ' · ' + c.ram + ' GiB RAM', c === pick)));
      chooseMachine(preferred);
    }
    function recommendRegion(previous) {
      reset();
      if (!data) return;
      const available = regions.filter(r => choices(data, mode.value).some(c => inRegion(c, r.id)));
      const preferred = recommend(data, mode.value);
      const selected = available.find(r => r.id === previous?.region) || available.find(r => inRegion(preferred, r.id));
      region.replaceChildren(...available.map(r => opt(r.id, r.name + ' · ' + r.id, r === selected)));
      chooseRegion(previous);
    }
    function lookup(delay, previous, resolved) {
      cancel();
      reset();
      consent.disabled = true;
      hub.hidden = true;
      hub.replaceChildren();
      data = current = null;
      advanced.hidden = true;
      region.replaceChildren();
      region.disabled = mode.disabled = true;
      const next = link.value.trim().replace(/\.gguf\?download=true$/, '.gguf') || preset.value;
      if (source !== next && !resolved) original = null;
      source = next;
      plan.textContent = source ? 'Menghitung kebutuhan model…' : 'Tempel link model atau pilih model dari daftar.';
      if (!source) return;
      pending = setTimeout(async () => {
        const controller = request = new AbortController();
        try {
          const response = resolved || await api('/cloud/vm-plan', { method: 'POST', body: { model: source }, signal: controller.signal });
          if (controller.signal.aborted) return;
          data = response;
          renderHub();
          for (const item of mode.options) item.disabled = !choices(data, item.value).length;
          if (mode.selectedOptions[0]?.disabled) mode.value = 'auto';
          region.disabled = mode.disabled = advanced.hidden = false;
          recommendRegion(previous);
        } catch (err) {
          if (!controller.signal.aborted) plan.replaceChildren(el('p', { class: 'inline-error' }, err.message),
            button('Coba lagi', 'refresh', () => lookup(0), 'small'));
        }
      }, delay);
    }
    link.oninput = () => { preset.value = ''; lookup(450); };
    link.onkeydown = e => { if (e.key === 'Enter') { e.preventDefault(); lookup(0); } };
    preset.onchange = () => { link.value = ''; lookup(0); if (!preset.value) link.focus(); };
    mode.onchange = () => recommendRegion({ region: region.value, zone: zone.value });
    region.onchange = () => chooseRegion();
    machine.onchange = () => chooseMachine();
    zone.onchange = () => checkCloud();
    disk.oninput = name.oninput = () => { reset(); display(); };
    consent.onchange = display;
    lookup(0);
    form.onsubmit = async event => {
      event.preventDefault();
      if (!project || !current || submit.disabled || !form.reportValidity() || saving) return;
      const body = { project, name: name.value, model: source, revision: data.revision, task: data.task, zone: zone.value,
        cpu: current.cpu, machine: current.machine, disk: disk.valueAsNumber, confirm: consent.checked };
      saving = true;
      const controls = [...form.elements].filter(c => !c.disabled);
      controls.forEach(c => { c.disabled = true; });
      submit.textContent = 'Memeriksa dan membuat VM…';
      try {
        const row = await api(route, { method: 'POST', body, signal });
        modal.close();
        render({ ...catalog, deployments: [row, ...catalog.deployments.filter(r => r.id !== row.id)] });
        rows.scrollIntoView({ block: 'nearest' });
        await refresh();
      } catch (err) {
        if (!signal.aborted) {
          notify(err.message, true);
          if (modal.open) {
            if (data.access) lookup(0);
            else checkCloud();
          }
        }
      }
      finally {
        saving = false;
        controls.forEach(c => { c.disabled = false; });
        submit.textContent = 'Buat VM dan deploy';
        reset();
      }
    };
  }
  refresh();
  return section;
}
