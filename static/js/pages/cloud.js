import { api, button, dialog, el, field, group, icon, idPath, notify, opt, store } from '../ui.js';
import { clearCatalog } from '../models.js';
import { cloudAccess, showGoogleResult } from './cloud-access.js';
import { cloudProject } from './cloud-project.js';

const cloudPath = '/cloud/models';
const statuses = { creating: 'Sedang disiapkan', ready: 'Siap', deleting: 'Sedang dihapus', failed: 'Gagal' };
const resourceSummary = '2 vCPU · 4 GiB RAM · 0–1 instance';

export function useCloudModel(providerId, model) {
  clearCatalog();
  store.set('model', { provider_id: providerId, model });
  location.hash = 'chat';
}

export function cloudModels(ctx) {
  let catalog, timer, version = 0, readyProviders;
  const signal = ctx.signal;
  const rows = el('div', { class: 'cloud-deployments' });
  const error = el('p', { class: 'inline-error', role: 'alert' });
  const connection = el('div', {});
  showGoogleResult();
  const deploy = button('Deploy model', 'plus', () => openCreate(), 'primary');
  deploy.disabled = true;
  const refreshButton = button('Segarkan deployment', 'refresh', refresh, 'icon-only');
  const element = el('section', { class: 'panel cloud-panel', 'aria-labelledby': 'cloud-model-heading' },
    el('div', { class: 'section-head' },
      el('div', {}, el('h2', { id: 'cloud-model-heading' }, 'Model di Google Cloud'),
        el('p', { class: 'muted' }, 'Jalankan model di layanan Cloud Run privat milik project Anda.')),
      group(refreshButton, deploy)),
    error, connection, rows);
  signal.addEventListener('abort', () => clearTimeout(timer), { once: true });

  function present(row, presets) {
    const status = el('span', { class: 'pill' + (row.status === 'ready' ? ' live' : '') },
      icon(({ ready: 'check', failed: 'alert', creating: 'clock', deleting: 'clock' })[row.status] || 'clock', 13),
      statuses[row.status] || row.status);
    const actions = group();
    if (row.status === 'ready' && row.provider_id)
      actions.append(button('Pakai di Chat', 'chat', () => useCloudModel(row.provider_id, row.model), 'small primary'));
    if (row.status === 'failed' && catalog.auth.available)
      actions.append(button('Coba lagi', 'refresh', () => openCreate(row), 'small'));
    if (row.status !== 'deleting')
      actions.append(button('Hapus', 'trash', () => openDelete(row), 'small danger'));
    return el('article', { class: 'cloud-row' },
      el('div', { class: 'section-head' }, el('h3', {}, row.service), status),
      el('p', { class: 'cloud-where' }, presets.find(p => p.id === row.model)?.label || row.model,
        ' · ', row.project, ' / ', row.region),
      row.message ? el('p', { class: row.status === 'failed' ? 'inline-error' : 'muted' }, row.message) : null,
      actions);
  }
  async function refresh() {
    if (signal.aborted) return;
    const requestVersion = ++version;
    clearTimeout(timer);
    refreshButton.disabled = true;
    try {
      const next = await api(cloudPath, { signal });
      if (signal.aborted || requestVersion !== version) return;
      const { presets, regions, deployments, auth } = next;
      catalog = next;
      error.textContent = '';
      deploy.disabled = !auth.available || !presets.length || !regions.length;
      connection.replaceChildren(cloudAccess(auth, signal, refresh));
      const ready = deployments.filter(d => d.status === 'ready' && d.provider_id).map(d => d.provider_id).sort().join(',');
      if (ready !== readyProviders) {
        if (readyProviders !== undefined) clearCatalog();
        ctx.fetchProviders().catch(() => {});
        readyProviders = ready;
      }
      rows.replaceChildren(...(deployments.length
        ? deployments.map(d => present(d, presets))
        : [el('p', { class: 'cloud-empty' }, 'Belum ada model yang di-deploy ke Google Cloud.')]));
    } catch (err) {
      if (!signal.aborted && requestVersion === version) error.textContent = 'Gagal memuat deployment. ' + err.message;
    } finally {
      if (!signal.aborted && requestVersion === version) {
        refreshButton.disabled = false;
        if (catalog?.deployments.some(d => d.status === 'creating' || d.status === 'deleting'))
          timer = setTimeout(refresh, 10000);
      }
    }
  }

  function openCreate(previous) {
    const controller = new AbortController();
    const stop = () => controller.abort();
    signal.addEventListener('abort', stop, { once: true });
    const service = el('input', { required: true, maxlength: 49, value: previous?.service || 'llm-inference',
      pattern: '[a-z]([a-z0-9\\-]{0,47}[a-z0-9])?', autocapitalize: 'none', spellcheck: 'false' });
    const region = el('select', {}, catalog.regions.map(r => opt(r, r, r === (previous?.region || 'asia-southeast2'))));
    const model = el('select', {}, catalog.presets.map(m => opt(m.id, m.label, m.id === previous?.model)));
    const consent = el('input', { type: 'checkbox', required: true });
    const submit = el('button', { class: 'btn primary', type: 'submit', disabled: true }, 'Buat layanan Cloud Run');
    let saving = false;
    const project = cloudProject(previous?.project || store.get('cloud-project', '') || catalog.auth.project || '', controller.signal, () => {
      submit.disabled = saving || !project.canDeploy();
    });
    const form = el('form', { class: 'stack' },
      project.view,
      el('div', { class: 'form-grid' }, field('Nama layanan', service, 'Gunakan huruf kecil, angka, dan tanda hubung.'), field('Region', region)),
      field('Model', model),
      el('div', { class: 'cloud-spec' }, el('strong', {}, resourceSummary),
        el('p', {}, 'Cloud Run dapat turun ke nol saat idle. Saat instance baru mulai, pemuatan model bisa memerlukan beberapa menit.')),
      el('label', { class: 'check cloud-consent' }, consent,
        el('span', {}, 'Saya menyetujui pembuatan layanan Cloud Run sungguhan dan biaya penggunaan pada project ini.')),
      group(submit));
    const modal = dialog('Deploy model ke Google Cloud', form);
    modal.addEventListener('close', () => {
      stop();
      signal.removeEventListener('abort', stop);
    }, { once: true });
    form.onsubmit = async event => {
      event.preventDefault();
      if (submit.disabled || !form.reportValidity()) return;
      const body = { project: project.value(), region: region.value, service: service.value.trim(), model: model.value, confirm: consent.checked };
      saving = true;
      submit.disabled = true;
      try {
        await api(cloudPath, { method: 'POST', body, signal });
        if (signal.aborted) return;
        store.set('cloud-project', body.project);
        modal.close();
        notify('Permintaan deployment dikirim.');
        await refresh();
      } catch (err) {
        if (!signal.aborted) { notify(err.message, true); await refresh(); }
      } finally {
        saving = false;
        submit.disabled = !project.canDeploy();
      }
    };
  }
  function openDelete(row) {
    const name = el('input', { required: true, autocomplete: 'off', spellcheck: 'false' });
    const submit = el('button', { type: 'submit', class: 'btn danger', disabled: true }, 'Hapus deployment');
    const form = el('form', { class: 'stack' },
      el('p', {}, 'Layanan ', el('strong', {}, row.service), ' di ', row.project, ' / ', row.region,
        ' beserta koneksi modelnya akan dihapus.'),
      field('Ketik ' + row.service + ' untuk mengonfirmasi', name), group(submit));
    const modal = dialog('Hapus deployment?', form);
    name.oninput = () => { submit.disabled = name.value !== row.service; };
    form.onsubmit = async event => {
      event.preventDefault();
      if (submit.disabled || name.value !== row.service) return;
      submit.disabled = true;
      name.disabled = true;
      try {
        await api(cloudPath + '/' + idPath(row.id), { method: 'DELETE', body: { confirm: true }, signal });
        if (signal.aborted) return;
        modal.close();
        clearCatalog();
        notify('Permintaan penghapusan dikirim.');
        await refresh();
      } catch (err) {
        if (!signal.aborted) { notify(err.message, true); await refresh(); }
        name.disabled = false;
        submit.disabled = false;
      }
    };
  }
  refresh();
  return element;
}
