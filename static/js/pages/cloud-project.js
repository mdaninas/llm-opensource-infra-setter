import { api, button, el, field, group, httpLink, idPath, opt } from '../ui.js';

const projectId = /^[a-z][a-z0-9-]{4,28}[a-z0-9]$/;
const manualOption = '@manual';
const needsActivation = data => data.run_enabled !== true || data.iam_enabled === false ||
  (Boolean(data.invoker) && data.iam_enabled !== true);

export function cloudProject(initial, signal, changed) {
  const picker = el('select', { disabled: true, 'aria-label': 'Project Google Cloud' }, opt('', 'Memuat project…'));
  const project = el('input', { value: initial, required: true, 'aria-label': 'Project ID', autocapitalize: 'none', autocomplete: 'off',
    spellcheck: 'false', maxlength: 30, placeholder: 'misalnya tim-model-123' });
  const manualField = field('Project ID', project, 'Salin Project ID dari Google Cloud Console. ID diawali huruf dan berisi 6–30 karakter.');
  manualField.hidden = true;
  const result = el('div', { class: 'cloud-project-status', 'aria-live': 'polite' });
  const discovery = el('p', { class: 'muted', role: 'status', hidden: true });
  const view = el('div', { class: 'stack cloud-project' }, field('Project Google Cloud', picker), discovery, manualField, result);
  let generation = 0, timer, allowed = false, setup, attempts = 0;
  const value = () => (picker.value === manualOption ? project.value : picker.value).trim();
  const active = (version) => !signal.aborted && version === generation;
  const setAllowed = (v) => { allowed = v; changed(); };
  const consoleLink = (path, label) => httpLink('https://console.cloud.google.com/' + path + '?project=' + encodeURIComponent(value()), label);

  async function loadProjects() {
    try {
      const response = await api('/cloud/projects', { signal });
      if (signal.aborted) return;
      const list = response.projects || [];
      picker.replaceChildren(opt('', 'Pilih project'), ...list.map(p => opt(p.id, p.name && p.name !== p.id ? p.name + ' · ' + p.id : p.id)),
        opt(manualOption, 'Masukkan Project ID lain…'));
      picker.value = initial && list.some(p => p.id === initial) ? initial
        : initial || !list.length ? manualOption : list.length === 1 ? list[0].id : '';
      if (response.message || !list.length) showDiscovery(response.message || 'Daftar project kosong. Anda dapat memasukkan Project ID yang sudah ada.');
    } catch (err) {
      if (signal.aborted) return;
      picker.replaceChildren(opt(manualOption, 'Masukkan Project ID'));
      showDiscovery('Daftar project gagal dimuat. ' + err.message);
    }
    picker.disabled = false;
    selectProject();
  }
  function showDiscovery(message) {
    discovery.replaceChildren(message + ' ', httpLink('https://console.cloud.google.com/cloud-resource-manager', 'Lihat project di Google Cloud'));
    discovery.hidden = false;
  }
  function selectProject() {
    manualField.hidden = picker.value !== manualOption;
    project.disabled = manualField.hidden;
    setup = null;
    attempts = 0;
    clearTimeout(timer);
    const version = ++generation;
    const id = value();
    setAllowed(false);
    result.replaceChildren();
    if (!id) return;
    if (!projectId.test(id)) {
      result.append(el('p', { class: 'inline-error' }, 'Project ID harus diawali huruf kecil, berisi 6–30 karakter dan diakhiri huruf atau angka.'));
      return;
    }
    result.textContent = 'Memeriksa kesiapan project…';
    timer = setTimeout(() => check(version), picker.value === manualOption ? 350 : 0);
  }
  async function check(version) {
    clearTimeout(timer);
    try {
      const data = await api('/cloud/projects/' + idPath(value()) + '/setup', { signal });
      if (!active(version)) return;
      showStatus(version, data);
    } catch (err) {
      if (!active(version)) return;
      if (attempts > 0) {
        showStatus(version, { ...setup, message: err.message });
        return;
      }
      result.replaceChildren(el('p', {}, 'Pemeriksaan project gagal. ' + err.message),
        group(button('Periksa lagi', 'refresh', selectProject, 'small'),
          consoleLink('apis/dashboard', 'Periksa API di Console')));
      // A caller can hold deployment permissions without Service Usage read access.
      setAllowed(!setup || (setup.billing_enabled !== false && setup.run_enabled !== false && setup.iam_enabled !== false));
    }
  }
  function showStatus(version, data) {
    setup = data;
    const waiting = attempts > 0 && needsActivation(data);
    if (waiting && --attempts > 0) {
      result.replaceChildren(el('p', {}, 'Menunggu Google Cloud mengaktifkan API… Status diperiksa otomatis setiap 5 detik.'),
        data.message ? el('p', { class: 'muted' }, data.message) : null);
      setAllowed(false);
      timer = setTimeout(() => check(version), 5000);
      return;
    }
    attempts = 0;
    draw(version);
    if (waiting) {
      setAllowed(false);
      result.prepend(el('p', { class: 'inline-error' }, 'Aktivasi belum terkonfirmasi. Klik Periksa lagi untuk memperbarui status.'));
    }
  }
  function draw(version) {
    const { run_enabled: run, billing_enabled: billing, iam_enabled: iam } = setup;
    const summary = [billing === true ? 'Billing aktif' : billing === false ? 'Billing belum aktif' : 'Status billing belum diketahui',
      run === true ? 'Cloud Run API aktif' : run === false ? 'Cloud Run API belum aktif' : 'Status Cloud Run API belum diketahui'];
    if (iam !== null && iam !== undefined) summary.push(iam ? 'IAM Credentials API aktif' : 'IAM Credentials API belum aktif');
    const actions = group();
    const activate = button('Aktifkan API yang diperlukan', 'plus', () => {
      clearTimeout(timer);
      result.replaceChildren(el('p', {}, 'Izinkan dashboard mengaktifkan API yang diperlukan untuk model di project ', el('strong', {}, value()), '?'),
        group(button('Ya, aktifkan API', 'check', () => enable(version), 'small primary'),
          button('Kembali', null, () => draw(version), 'small')));
    }, 'small');
    if (needsActivation(setup)) actions.append(activate);
    if (billing !== true) actions.append(consoleLink('billing/linkedaccount', 'Buka Billing'));
    actions.append(button('Periksa lagi', 'refresh', selectProject, 'small'));
    const access = el('details', {},
      el('summary', {}, 'Izin akses project'),
      el('p', {}, 'Akun deployment memerlukan izin untuk mengelola Cloud Run dan memakai service account runtime.'),
      setup.invoker ? el('p', {}, 'Untuk chat, beri akun Google izin Service Account OpenID Connect Identity Token Creator pada ',
        el('code', {}, setup.invoker), '. Beri service account tersebut akses Cloud Run Invoker pada layanan.') : null,
      group(consoleLink('iam-admin/iam', 'Kelola IAM'), consoleLink('iam-admin/serviceaccounts', 'Lihat service account')));
    if (run !== true) access.append(consoleLink('apis/library/run.googleapis.com', 'Buka Cloud Run API'));
    result.replaceChildren(el('p', {}, summary.join(' · ')), setup.message ? el('p', { class: 'muted' }, setup.message) : '',
      actions, access);
    setAllowed(billing !== false && run !== false && iam !== false);
  }
  async function enable(version) {
    if (!active(version)) return;
    const id = value();
    const requestVersion = ++generation;
    clearTimeout(timer);
    result.textContent = 'Mengaktifkan API pada project ' + id + '…';
    setAllowed(false);
    try {
      const data = await api('/cloud/projects/' + idPath(id) + '/enable', { method: 'POST', body: { confirm: true }, signal });
      if (!active(requestVersion)) return;
      attempts = data.pending ? 25 : 0;
      showStatus(requestVersion, data);
    } catch (err) {
      if (!active(requestVersion)) return;
      draw(requestVersion);
      result.prepend(el('p', { class: 'inline-error' }, err.message));
    }
  }
  picker.onchange = selectProject;
  project.oninput = selectProject;
  signal.addEventListener('abort', () => { clearTimeout(timer); }, { once: true });
  loadProjects();
  return { view, value, canDeploy: () => allowed && projectId.test(value()) };
}
