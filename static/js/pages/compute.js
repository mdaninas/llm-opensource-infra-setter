import { api, el, group, button, field, opt, dialog, idPath, store, notify, httpLink } from '../ui.js';
import { clearCatalog } from '../models.js';
import { estimate } from '../infra.js';

const route = '/cloud/vms';
const stages = {
  creating: 'Membuat VM', installing: 'Memasang dependensi', downloading: 'Mengunduh model',
  starting: 'Menjalankan inferensi', ready: 'Siap', stopping: 'Mematikan VM', stopped: 'Mati',
  checking: 'Memeriksa koneksi', deleting: 'Menghapus VM', failed: 'Gagal'
};
const steps = ['creating', 'installing', 'downloading', 'starting', 'ready'];
const labels = { start: 'Nyalakan', stop: 'Matikan', delete: 'Hapus VM', retry: 'Coba lagi' };

export function vmPlan(model, region, cpu, disk) {
  const spec = estimate({ params: model.params, bits: 4, tokens: 2048, parallel: 1,
    kvKiB: 128, reserve: 15, capacity: cpu * 4 });
  // Budget assumptions for balanced disk and ephemeral IPv4. No discounts or egress.
  const diskMonth = disk * (region.id === 'us-central1' ? 0.10 : 0.14);
  const hourly = region.rate * cpu / 2 + 0.005 + diskMonth / 730;
  return { ...spec, diskMonth, hourly, minimum: Math.max(30, spec.disk),
    fits: cpu >= model.min && cpu * 4 >= spec.cpuRam && disk >= Math.max(30, spec.disk) && disk <= 200 };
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
    create.disabled = !data.project;
    info.textContent = data.project ? data.project + ' · ' + data.account + ' · CPU melalui IAP'
      : 'Untuk membuat VM, buka dashboard dengan login di Cloud Shell pada project tujuan.';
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
    function use(page) {
      clearCatalog();
      store.set('model', { provider_id: row.provider_id, model: row.model });
      location.hash = page;
    }
    if (row.status !== 'deleting') {
      if (row.status === 'ready') actions.append(
        button('Pakai di Chat', 'chat', () => use('chat'), 'small primary'),
        button('Pakai di Arena', 'arena', () => use('arena'), 'small'));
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
      step >= 0 && step < 4 ? el('progress', { max: 5, value: step + 1, 'aria-label': stages[row.status] }) : null,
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
    const { project, account, models, regions, cpus } = catalog;
    const name = el('input', { required: true, maxlength: 63, value: 'llm-' + Date.now().toString(36),
      pattern: '[a-z]([a-z0-9\\-]{0,61}[a-z0-9])?', autocapitalize: 'none', spellcheck: 'false' });
    const model = el('select', {}, models.map(m => opt(m.id, m.id)));
    const region = el('select', {}, regions.map(r => opt(r.id, r.name + ' · ' + r.id)));
    const zone = el('select', {}, ...['a','b','c'].map(z => opt(z, z)));
    const machine = el('select', {}, cpus.map(n => opt(String(n), 'e2-standard-' + n + ' · ' + n + ' vCPU · ' + n * 4 + ' GiB')));
    const disk = el('input', { type: 'number', value: 30, min: 30, max: 200, required: true });
    const plan = el('div', { class: 'cloud-spec', 'aria-live': 'polite' });
    const consent = el('input', { type: 'checkbox', required: true });
    const submit = el('button', { class: 'btn primary', type: 'submit', disabled: true }, 'Buat VM dan deploy');
    const form = el('form', { class: 'stack' },
      el('p', { class: 'muted' }, project, ' · ', account),
      field('Model Hugging Face · Q4_K_M', model),
      el('div', { class: 'form-grid' }, field('Nama VM', name), field('Disk boot (GB)', disk)),
      el('div', { class: 'form-grid' }, field('Region', region), field('Zona', zone)),
      field('Mesin CPU', machine), plan,
      el('label', { class: 'check cloud-consent' }, consent,
        el('span', {}, 'Saya menyetujui biaya VM dan disk, aktivasi API Compute Engine dan IAP, serta aturan firewall khusus IAP di jaringan default. VM terus ditagih sampai dimatikan atau dihapus.')),
      group(submit));
    const modal = dialog('Buat VM Compute Engine', form);
    let saving = false;
    function update() {
      const m = models[model.selectedIndex], r = regions[region.selectedIndex];
      const spec = vmPlan(m, r, Number(machine.value), disk.valueAsNumber || 0);
      submit.disabled = saving || !consent.checked || !spec.fits;
      plan.replaceChildren(
        el('strong', {}, 'Estimasi minimum · ' + m.min + ' vCPU · ' + spec.cpuRam + ' GiB RAM · ' + spec.minimum + ' GB disk'),
        el('p', {}, 'CPU tanpa GPU · VRAM jika memakai GPU ≈ ' + spec.required.toFixed(1) + ' GiB · 2.048 token · 1 sesi'),
        el('p', {}, httpLink('https://huggingface.co/' + m.id, 'Lihat model dan lisensi')),
        el('hr'),
        el('strong', {}, '≈ US$' + spec.hourly.toFixed(3) + '/jam · US$' + (spec.hourly * 730).toFixed(2) + '/bulan'),
        el('p', {}, 'Asumsi 730 jam, IPv4 sementara dan disk termasuk. Saat mati, disk ≈ US$' + spec.diskMonth.toFixed(2) + '/bulan. Tarif indikatif, di luar transfer data dan pajak.'),
        !spec.fits ? el('p', { class: 'inline-error' }, 'Pilih mesin atau disk sesuai estimasi minimum.') : null);
    }
    form.oninput = event => {
      if (event.target !== consent) consent.checked = false;
      if (event.target === model && Number(machine.value) < models[model.selectedIndex].min)
        machine.value = String(models[model.selectedIndex].min);
      update();
    };
    update();
    form.onsubmit = async event => {
      event.preventDefault();
      if (submit.disabled || !form.reportValidity() || saving) return;
      const body = { project, name: name.value, model: model.value, zone: region.value + '-' + zone.value,
        cpu: Number(machine.value), disk: disk.valueAsNumber, confirm: consent.checked };
      saving = submit.disabled = true;
      try {
        const row = await api(route, { method: 'POST', body, signal });
        modal.close();
        render({ ...catalog, deployments: [row, ...catalog.deployments.filter(r => r.id !== row.id)] });
        rows.scrollIntoView({ block: 'nearest' });
        await refresh();
      } catch (err) { if (!signal.aborted) notify(err.message, true); }
      finally { saving = false; update(); }
    };
  }
  refresh();
  return section;
}
