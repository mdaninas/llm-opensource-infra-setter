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

const both = ['global', 'regional'];

export function canRequestBoth(quotas) {
  return both.every(scope => quotas[scope].remaining < 1 && requestTarget(quotas[scope]) != null);
}

// Only use the model ID returned by the planner, never the raw Hub URL or credentials.
export function quotaReason({ model, task, vram, machine, gpu, region }, limits) {
  const workload = task ? ' untuk ' + task.toLowerCase() : '';
  const memory = vram > 0 ? ' Estimasi kebutuhan VRAM model ini ' + vram + ' GiB.' : '';
  const requested = [];
  if (limits.global) requested.push('batas GPU global menjadi ' + limits.global);
  if (limits.regional) requested.push('batas ' + gpu + ' di ' + region + ' menjadi ' + limits.regional);
  return 'Saya akan menjalankan model ' + model + workload + ' pada VM ' + machine + ' di ' + region +
    ' dengan satu GPU ' + gpu + '.' + memory +
    (requested.length ? ' Mohon naikkan ' + requested.join(' dan ') + '.' : '');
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

export function gpuQuotaDialog(options) {
  const { project, account, machine, zone, gpu, region, signal, recheck } = options;
  const target = { project, machine, zone };
  const scopes = { global: 'Semua region', regional: gpu + ' · ' + region };
  const submitted = {};
  const draft = { email: account || '', limits: {}, reason: null };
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
      const first = !quotas;
      quotas = result;
      // On first use, present the populated form right away. Keep prior decisions visible on return.
      if (first && canRequestBoth(quotas) && both.every(scope => !quotas[scope].request)) edit(both);
      else render();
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

  function row(scope, failure) {
    const q = quotas[scope];
    const next = requestTarget(q);
    const action = next == null ? null : button(failure ? 'Coba lagi' : 'Ajukan', 'plus', () => edit([scope]), 'small');
    action?.setAttribute('aria-label', 'Ajukan kuota ' + scope);
    return el('section', { class: 'gpu-request' },
      el('div', { class: 'section-head' },
        el('div', {}, el('h3', {}, scopes[scope]), el('small', {},
          'Batas ' + q.limit + ' GPU · ' + q.usage + ' terpakai · ' + q.remaining + ' tersedia')), action),
      q.request ? requestInfo(q.request) : el('span', { class: 'muted' }, 'Belum ada pengajuan.'),
      failure ? el('p', { class: 'inline-error', role: 'alert' }, failure) : null,
      q.blocked ? el('p', { class: 'inline-error' }, q.blocked) :
        q.request?.granted > q.limit ? el('p', {}, 'Menunggu perubahan batas aktif di Compute Engine.') : null);
  }

  function render(message, errors = {}) {
    clearTimeout(timer);
    const pending = Object.keys(scopes).some(scope => {
      const q = quotas[scope];
      return q.request?.status === 'pending' || q.request?.granted > q.limit;
    });
    const warning = quotaWarning(quotas);
    body.replaceChildren(
      ...(message ? [el('strong', { role: 'status' }, message)] : []),
      el('p', {}, warning || 'Kuota saat ini cukup untuk satu GPU.'),
      row('global', errors.global), row('regional', errors.regional),
      ...(canRequestBoth(quotas) ? [button('Ajukan global & regional', 'plus', () => edit(both), 'primary')] : []),
      el('p', { class: 'muted' }, 'Google menilai setiap pengajuan secara terpisah.' +
        (pending ? ' Status diperiksa otomatis setiap menit selama dialog ini terbuka.' : '')),
      group(button('Periksa status', 'refresh', () => load()),
        button('Kembali & periksa kuota VM', 'check', () => { close(); recheck(); })));
    if (pending) timer = setTimeout(() => load(), 60000);
  }

  function edit(selected) {
    clearTimeout(timer);
    const combined = selected.length === 2;
    const scope = selected[0];
    const amounts = {};
    const fields = selected.map(key => {
      const minimum = requestTarget(quotas[key]);
      const amount = amounts[key] = el('input', {
        type: 'number', min: minimum, max: maxTarget, step: 1, required: true,
        value: Math.max(minimum, draft.limits[key] || 0)
      });
      return field('Batas ' + key + ' (GPU)', amount, 'Saat ini ' + quotas[key].limit + ' · ' + scopes[key]);
    });
    const limits = () => Object.fromEntries(selected.map(key => [key, amounts[key].valueAsNumber]));
    const email = el('input', { type: 'email', autocomplete: 'email', required: true, value: draft.email, maxlength: 254 });
    const reason = el('textarea', { rows: 5, required: true, maxlength: 1000,
      value: draft.reason ?? quotaReason(options, limits()) });
    const reset = button('Isi ulang otomatis', 'refresh', () => {
      draft.reason = null;
      reason.value = quotaReason(options, limits());
      reason.setCustomValidity('');
      reset.hidden = true;
    }, 'quiet small');
    reset.hidden = draft.reason === null;
    reason.oninput = () => {
      draft.reason = reason.value;
      reset.hidden = false;
      reason.setCustomValidity(reason.value.trim() ? '' : 'Isi alasan pengajuan.');
    };
    email.oninput = () => { draft.email = email.value; };
    for (const key of selected) {
      amounts[key].oninput = () => {
        draft.limits[key] = amounts[key].valueAsNumber;
        if (draft.reason === null) reason.value = quotaReason(options, limits());
      };
    }
    const submitLabel = combined ? 'Kirim kedua pengajuan' : 'Kirim pengajuan ' + scope;
    // The explicit send button is the confirmation. Enter in a field must never send a request.
    const submit = button(submitLabel, 'send', submitRequest, 'primary');
    const error = el('p', { class: 'inline-error', role: 'alert', hidden: true });
    const form = el('form', { class: 'stack gpu-quota-form' },
      el('div', { class: 'gpu-request' },
        el('h3', {}, combined ? 'Kuota global dan regional' : 'Kuota ' + scope),
        el('p', {}, combined ? 'Kedua batas berlaku untuk satu GPU pada VM yang sama.' : 'Masukkan total batas baru.'),
        el('div', { class: combined ? 'form-grid' : '' }, fields)),
      field('Email kontak', email),
      el('div', { class: 'gpu-reason' }, field('Alasan pengajuan', reason), reset),
      el('p', { class: 'muted' }, 'Dengan menekan tombol kirim, Anda menyetujui pengiriman batas kuota, email, dan alasan ke Google Cloud.' +
        (combined ? ' Google menilai kedua pengajuan secara terpisah.' : '')),
      error, group(submit, button(combined ? 'Lihat status atau ajukan terpisah' : 'Batal', null, () => render(), 'quiet small')));
    form.onsubmit = event => event.preventDefault();
    body.replaceChildren(form);
    modal.scrollTop = 0;

    async function submitRequest() {
      if (submit.disabled || !modal.open || !form.reportValidity()) return;
      const values = limits();
      const common = { ...target, email: email.value.trim(), reason: reason.value.trim(), confirm: true };
      const controls = [...form.elements];
      controls.forEach(c => { c.disabled = true; });
      error.hidden = true;
      submit.textContent = 'Mengirim…';
      try {
        if (combined) {
          const result = await send('request-both', { ...common, ...values });
          if (!modal.open) return;
          const failures = {};
          const sent = [];
          for (const key of both) {
            const item = result[key];
            quotas[key] = item.quota;
            if (item.sent) {
              submitted[key] = item.quota.request;
              sent.push(key);
            }
            if (item.error) failures[key] = item.error;
          }
          const message = sent.length ? 'Pengajuan kuota ' + sent.join(' dan ') + ' terkirim.'
            : 'Tidak ada pengajuan baru yang dikirim. Periksa status tiap kuota.';
          render(message, failures);
        } else {
          const updated = await send('request', { ...common, scope, target: values[scope] });
          if (!modal.open) return;
          quotas[scope] = updated;
          submitted[scope] = updated.request;
          render('Pengajuan kuota ' + scope + ' terkirim.');
        }
        modal.scrollTop = 0;
      } catch (err) {
        if (!modal.open) return;
        controls.forEach(c => { c.disabled = false; });
        submit.replaceChildren(icon('send'), submitLabel);
        error.textContent = err.message;
        error.hidden = false;
      }
    }
  }

  load();
}
