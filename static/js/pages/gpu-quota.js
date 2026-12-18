import { api, button, dialog, el, field, group, icon } from '../ui.js';

const path = '/cloud/gpu-quota/';
const maxTarget = 2147483647;
const statuses = {
  pending: 'Dalam peninjauan', approved: 'Disetujui', partial: 'Disetujui sebagian',
  denied: 'Ditolak', closed: 'Ditutup'
};

export function quotaWarning({ global, regional }) {
  const lacking = [global, regional].filter(q => q.remaining < 1);
  if (!lacking.length) return '';
  const scope = lacking.length === 2 ? 'global dan regional' : lacking[0] === global ? 'global' : 'regional';
  return (lacking.every(q => q.limit === 0) ? 'Batas kuota ' + scope + ' masih nol.'
    : 'Kuota ' + scope + ' belum cukup.') + ' Deploy memerlukan 1 GPU tersedia di kedua cakupan.';
}

export function requestTarget(quota) {
  if (quota.blocked || quota.request?.status === 'pending' || quota.request?.granted === -1 ||
      quota.request?.granted > quota.limit) return null;
  const next = Math.max(quota.limit, quota.usage) + 1;
  return Number.isSafeInteger(next) && next > 0 && next <= maxTarget ? next : null;
}

// The list of preferences can lag behind a successful write. Keep the
// response from Google visible until the list catches up in this dialog.
export function syncRequest(current, submitted) {
  if (!submitted) return current;
  if (!current || Date.parse(current.updated_at) < Date.parse(submitted.updated_at)) return submitted;
  return current;
}

function requestInfo(request) {
  const updated = Date.parse(request.updated_at);
  const count = n => n === -1 ? 'tanpa batas' : n + ' GPU';
  return el('div', { class: 'gpu-request-info' },
    el('span', { class: 'pill', 'data-status': request.status }, statuses[request.status] || 'Status belum tersedia'),
    el('span', {}, 'Diminta ' + count(request.requested) +
      (request.granted != null ? ' · Diberikan ' + count(request.granted) : '')),
    request.detail ? el('p', {}, request.detail) : null,
    el('small', {}, [request.id && 'ID ' + request.id, Number.isFinite(updated) &&
      new Date(updated).toLocaleString('id-ID', { dateStyle: 'medium', timeStyle: 'short' })].filter(Boolean).join(' · ')));
}

export function gpuQuotaDialog({ project, account, machine, zone, gpu, region, signal, recheck }) {
  const target = { project, machine, zone };
  const scopes = { global: 'Semua region', regional: gpu + ' · ' + region };
  const submitted = {};
  const controller = new AbortController();
  const send = (action, body) => api(path + action, { method: 'POST', signal: controller.signal, body });
  const body = el('div', { class: 'stack gpu-requests' });
  const modal = dialog('Pengajuan kuota GPU', el('p', { class: 'muted' }, project + ' · ' + account), body);
  const close = () => modal.close();
  let quotas, timer;
  signal.addEventListener('abort', close, { once: true, signal: controller.signal });
  modal.addEventListener('close', () => {
    clearTimeout(timer);
    controller.abort();
  }, { once: true });

  function showActivation(message, confirm = false) {
    quotas = null;
    body.replaceChildren(el('p', {}, message || 'Cloud Quotas API belum aktif.'),
      ...(confirm ? [el('p', {}, 'Aktifkan Cloud Quotas API untuk ' + project + '? Langkah ini hanya mengaktifkan API.')] : []),
      confirm ? group(button('Ya, aktifkan API', 'check', () => load(true), 'primary'),
        button('Batal', null, () => showActivation(message))) :
        group(button('Aktifkan Cloud Quotas API', 'plus', () => showActivation(message, true), 'primary'),
          button('Periksa status', 'refresh', () => load())));
  }

  async function load(enable = false) {
    clearTimeout(timer);
    if (!modal.open) return;
    body.inert = true;
    const loading = el('p', { class: 'muted', role: 'status' },
      enable ? 'Mengaktifkan Cloud Quotas API…' : 'Memeriksa status pengajuan…');
    if (quotas && !enable) body.append(loading);
    else body.replaceChildren(loading);
    try {
      if (enable) await send('enable', { project, confirm: true });
      const result = await send('status', target);
      if (!modal.open) return;
      if (result.api_disabled) return showActivation(result.message);
      for (const scope of Object.keys(scopes)) {
        const quota = result[scope];
        quota.request = syncRequest(quota.request, submitted[scope]);
        if (quota.request !== submitted[scope]) delete submitted[scope];
      }
      quotas = result;
      render();
    } catch (err) {
      if (!modal.open) return;
      const error = el('p', { class: 'inline-error', role: 'alert' }, err.message);
      if (quotas && !enable) {
        render('Data terakhir ditampilkan. Status belum dapat diperbarui.');
        body.prepend(error);
      } else body.replaceChildren(error, group(button('Periksa status', 'refresh', () => load())));
    } finally {
      body.inert = false;
    }
  }

  function row(scope) {
    const q = quotas[scope];
    const next = requestTarget(q);
    const action = next == null ? null : button('Ajukan', 'plus', () => edit(scope, next), 'small');
    action?.setAttribute('aria-label', 'Ajukan kuota ' + scope);
    return el('section', { class: 'gpu-request' },
      el('div', { class: 'section-head' },
        el('div', {}, el('h3', {}, scopes[scope]), el('small', {},
          'Batas ' + q.limit + ' GPU · ' + q.usage + ' terpakai · ' + q.remaining + ' tersedia')), action),
      q.request ? requestInfo(q.request) : el('span', { class: 'muted' }, 'Belum ada pengajuan.'),
      q.blocked ? el('p', { class: 'inline-error' }, q.blocked) :
        q.request?.granted > q.limit ? el('p', {}, 'Menunggu perubahan batas aktif di Compute Engine.') : null);
  }

  function render(message) {
    clearTimeout(timer);
    const pending = Object.keys(scopes).some(scope => {
      const q = quotas[scope];
      return q.request?.status === 'pending' || q.request?.granted > q.limit;
    });
    const warning = quotaWarning(quotas);
    body.replaceChildren(
      ...(message ? [el('strong', { role: 'status' }, message)] : []),
      el('p', {}, warning || 'Kuota saat ini cukup untuk satu GPU.'),
      row('global'), row('regional'),
      el('p', { class: 'muted' }, 'Google menilai setiap pengajuan secara terpisah.' +
        (pending ? ' Status diperiksa otomatis setiap menit selama dialog ini terbuka.' : '')),
      group(button('Periksa status', 'refresh', () => load()),
        button('Kembali & periksa kuota VM', 'check', () => { close(); recheck(); })));
    if (pending) timer = setTimeout(() => load(), 60000);
  }

  function edit(scope, minimum) {
    clearTimeout(timer);
    const amount = el('input', { type: 'number', min: minimum, max: maxTarget, step: 1, value: minimum, required: true });
    const email = el('input', { type: 'email', autocomplete: 'email', required: true, value: account || '', maxlength: 254 });
    const reason = el('textarea', { rows: 3, required: true, maxlength: 1000,
      placeholder: 'Jelaskan beban kerja, jumlah GPU, dan alasan kenaikan kuota.' });
    const consent = el('input', { type: 'checkbox', required: true });
    const submit = el('button', { class: 'btn primary', type: 'submit', disabled: true }, icon('send'), 'Kirim pengajuan');
    const error = el('p', { class: 'inline-error', role: 'alert', hidden: true });
    const form = el('form', { class: 'stack' },
      el('h3', {}, 'Ajukan kuota ' + scope + ' · ' + scopes[scope]),
      field('Batas baru (GPU)', amount, 'Batas saat ini ' + quotas[scope].limit + ' GPU. Isi total yang dibutuhkan.'),
      field('Email kontak', email), field('Alasan pengajuan', reason),
      el('label', { class: 'check cloud-consent' }, consent, el('span', {},
        'Saya menyetujui pengiriman jumlah GPU, email, dan alasan ke Google Cloud untuk project ' + project + '.')),
      error, group(submit, button('Batal', null, () => render())));
    body.replaceChildren(form);
    amount.focus();
    form.oninput = event => {
      if (event.target !== consent) consent.checked = false;
      reason.setCustomValidity(reason.value.trim() ? '' : 'Isi alasan pengajuan.');
      submit.disabled = !consent.checked;
    };
    form.onsubmit = async event => {
      event.preventDefault();
      if (!consent.checked || submit.disabled || !form.reportValidity()) return;
      const payload = { ...target, scope, target: amount.valueAsNumber, email: email.value.trim(),
        reason: reason.value.trim(), confirm: true };
      const controls = [...form.elements];
      controls.forEach(c => { c.disabled = true; });
      error.hidden = true;
      submit.textContent = 'Mengirim…';
      try {
        const updated = await send('request', payload);
        if (!modal.open) return;
        quotas[scope] = updated;
        submitted[scope] = updated.request;
        render('Pengajuan kuota ' + scope + ' terkirim.');
      } catch (err) {
        if (!modal.open) return;
        controls.forEach(c => { c.disabled = false; });
        consent.checked = false;
        submit.disabled = true;
        submit.textContent = 'Kirim pengajuan';
        error.textContent = err.message;
        error.hidden = false;
      }
    };
  }

  load();
}
