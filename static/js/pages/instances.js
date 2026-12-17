import { api, button, el, group, heading, httpLink, icon, opt, store, table } from '../ui.js';
import { computeModels } from './compute.js';

const statuses = {
  RUNNING: 'Aktif', TERMINATED: 'Mati', STOPPING: 'Mematikan',
  STAGING: 'Menyiapkan', PROVISIONING: 'Membuat', SUSPENDED: 'Ditangguhkan',
  SUSPENDING: 'Menangguhkan', REPAIRING: 'Memperbaiki'
};

export function instancesPage(view, ctx) {
  const { signal } = ctx;
  const project = el('input', { placeholder: 'Project ID', 'aria-label': 'Project ID',
    maxlength: 30, spellcheck: 'false', autocapitalize: 'none', required: true,
    pattern: '[a-z][a-z0-9\\-]{4,28}[a-z0-9]', list: 'vm-projects' });
  const options = el('datalist', { id: 'vm-projects' });
  const submit = el('button', { class: 'btn', type: 'submit' }, 'Tampilkan VM');
  const picker = el('form', { class: 'actions', hidden: true }, project, options, submit);
  const summary = el('div', { class: 'actions' });
  const rows = el('div', { class: 'stack', 'aria-live': 'polite' });
  const refresh = button('Segarkan', 'refresh', () => load(current));
  const search = el('input', { type: 'search', placeholder: 'Cari nama, mesin, atau zona',
    'aria-label': 'Cari VM' });
  const filter = el('select', { 'aria-label': 'Status VM' },
    opt('', 'Semua status'), opt('RUNNING', 'Aktif'), opt('TERMINATED', 'Mati'), opt('other', 'Lainnya'));
  const tools = el('div', { class: 'section-head', hidden: true }, summary, group(search, filter));
  const connect = el('a', { class: 'btn', href: '#server' }, icon('provider'), 'Koneksi Google Cloud');
  view.replaceChildren(
    heading('Daftar VM', 'Instance Compute Engine di semua zona project Anda.', refresh),
    computeModels(ctx, () => { if (!refresh.disabled) load(current); }),
    el('section', { class: 'panel' }, picker, tools, rows),
    group(el('a', { href: '#specs', class: 'btn' }, icon('gpu'), 'Cek spek minimum'),
      el('a', { href: '#server', class: 'btn' }, icon('server'), 'Server & VM')));
  let list = [], current = '';
  function draw() {
    const term = search.value.trim().toLowerCase();
    const shown = list.filter(vm => [vm.name, vm.machine, vm.zone].join(' ').toLowerCase().includes(term)
      && (!filter.value || (filter.value === 'other'
        ? !['RUNNING', 'TERMINATED'].includes(vm.status) : vm.status === filter.value)));
    summary.replaceChildren(el('strong', {}, current), el('span', { class: 'pill' }, list.length + ' VM'),
      el('span', { class: 'muted' }, list.filter(v => v.status === 'RUNNING').length + ' aktif'));
    rows.replaceChildren(table(['Nama VM', 'Status', 'Tipe mesin', 'Zona', 'Dibuat'], shown.map(vm => [
      httpLink('https://console.cloud.google.com/compute/instancesDetail/zones/' +
        encodeURIComponent(vm.zone) + '/instances/' + encodeURIComponent(vm.name) + '?project=' +
        encodeURIComponent(current), vm.name),
      el('span', { class: 'pill' + (vm.status === 'RUNNING' ? ' live' : ''), title: vm.status },
        statuses[vm.status] || vm.status),
      vm.machine, vm.zone,
      vm.created ? new Date(vm.created).toLocaleDateString('id-ID', { dateStyle: 'medium' }) : '—'
    ]), list.length ? 'Tidak ada VM yang cocok dengan filter.' : 'Belum ada VM di project ini.'));
  }
  async function load(id) {
    refresh.disabled = submit.disabled = project.disabled = true;
    tools.hidden = true;
    rows.replaceChildren(el('p', { class: 'muted' }, 'Memuat daftar VM…'));
    try {
      const fetchList = id => api('/cloud/instances' + (id ? '?project=' + encodeURIComponent(id) : ''), { signal });
      let data = await fetchList(id);
      if (data.source === 'select') {
        const { projects } = await api('/cloud/projects', { signal });
        options.replaceChildren(...projects.map(p => opt(p.id, p.name)));
        if (projects.length !== 1) {
          picker.hidden = false;
          rows.replaceChildren(el('p', {}, 'Pilih project atau masukkan Project ID untuk melihat VM.'));
          return;
        }
        data = await fetchList(projects[0].id);
      }
      if (signal.aborted) return;
      picker.hidden = data.source === 'shell';
      if (current !== data.project) search.value = filter.value = '';
      current = project.value = data.project;
      if (data.source === 'compute') store.set('vm-project', current);
      list = data.instances;
      tools.hidden = false;
      draw();
    } catch (err) {
      if (signal.aborted) return;
      picker.hidden = false;
      rows.replaceChildren(el('p', { class: 'inline-error', role: 'alert' },
        'Daftar VM belum dapat dimuat. ' + err.message), group(connect));
    } finally {
      refresh.disabled = submit.disabled = project.disabled = false;
    }
  }
  picker.onsubmit = event => { event.preventDefault(); load(project.value.trim()); };
  search.oninput = filter.onchange = draw;
  return load(store.get('vm-project', '') || store.get('cloud-project', ''));
}
