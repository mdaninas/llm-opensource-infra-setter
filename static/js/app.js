import {
  api,
  el,
  icon,
  button,
  heading,
  panel,
  group,
  field,
  guarded,
  store,
  idPath
} from './ui.js';
import { chatPage, clearChatDrafts, discardChatDraft } from './pages/chat.js';
import { providerPage, serverPage } from './pages/admin.js';
import { specsPage } from './pages/specs.js';
import { instancesPage } from './pages/instances.js';

const root = document.querySelector('#app');
const nav = [
  ['instances', 'Daftar VM', 'monitor'],
  ['chat', 'Chat', 'chat'],
  ['providers', 'Provider', 'provider'],
  ['specs', 'Cek spek minimum', 'gpu'],
  ['server', 'Server & VM', 'server'],
  ['settings', 'Pengaturan', 'settings']
];
let auth = {},
  activeRoute,
  generation = 0,
  historyVersion = 0,
  vmTimer,
  vmLabel,
  themeControl;
let historyHost,
  historyRows = [],
  historySearch,
  searchButton,
  providerCount,
  main,
  crumb,
  banner,
  mobileNav,
  menuButton;
const systemTheme = matchMedia('(prefers-color-scheme: dark)');
const narrowScreen = matchMedia('(max-width: 800px)');
function preferredTheme() {
  const mode = store.get('theme', 'system');
  return ['system', 'light', 'dark'].includes(mode) ? mode : 'system';
}
function theme(mode = preferredTheme()) {
  const dark = mode === 'dark' || (mode === 'system' && systemTheme.matches);
  document.documentElement.dataset.theme = dark ? 'dark' : 'light';
  if (themeControl) {
    const action = dark ? 'Gunakan tema terang' : 'Gunakan tema gelap';
    themeControl.replaceChildren(icon(dark ? 'sun' : 'moon', 17));
    themeControl.title = action;
    themeControl.setAttribute('aria-label', action);
  }
  document.querySelector('meta[name="theme-color"]').content = dark ? '#111111' : '#fafafa';
}
function changeTheme(mode) {
  store.set('theme', mode);
  theme(mode);
}
theme();
systemTheme.addEventListener('change', () => theme());
const current = () => {
  const [page, id, child, conversation] = location.hash.slice(1).split('/');
  if (page === 'instances' && id && ['chat','transcribe'].includes(child)) {
    return { page: 'chat', speech: child === 'transcribe', vm: decodeURIComponent(id), id: conversation ? decodeURIComponent(conversation) : '' };
  }
  return {
    page: nav.some(([key]) => key === page) ? page : 'instances',
    id: id ? decodeURIComponent(id) : ''
  };
};
const chatRoot = vm => vm ? '#instances/' + idPath(vm) + '/chat' : '#chat';
const scopeQuery = vm => vm ? '?vm=' + idPath(vm) : '';
function setDrawer(open) {
  if (!mobileNav?.isConnected) return;
  const visible = open && narrowScreen.matches;
  mobileNav.classList.toggle('open', visible);
  mobileNav.inert = narrowScreen.matches && !visible;
  menuButton.setAttribute('aria-expanded', String(visible));
  if (visible) {
    mobileNav.setAttribute('role', 'dialog');
    mobileNav.setAttribute('aria-modal', 'true');
    mobileNav.setAttribute('aria-label', 'Menu dashboard');
  } else {
    mobileNav.removeAttribute('role');
    mobileNav.removeAttribute('aria-modal');
    mobileNav.removeAttribute('aria-label');
  }
  main.closest('.workspace').inert = visible;
  document.body.classList.toggle('drawer-open', visible);
}
function closeNav() {
  if (!mobileNav?.classList.contains('open')) return;
  setDrawer(false);
  menuButton.focus({ preventScroll: true });
}
function openNav() {
  setDrawer(true);
  mobileNav.querySelector('.drawer-close').focus();
}
narrowScreen.addEventListener('change', () => setDrawer(false));
function newChat() {
  closeNav();
  const { vm } = current();
  discardChatDraft(vm ? 'vm/' + vm + '/' : '');
  if (location.hash === chatRoot(vm)) {
    navigate();
  } else {
    location.hash = chatRoot(vm);
  }
}
function brand() {
  return el(
    'a',
    { class: 'brand', href: '#instances', 'aria-label': 'LLM Dashboard' },
    el('span', { class: 'brand-mark' }, icon('brand', 21)),
    el('span', {}, 'LLM', el('span', { class: 'brand-sub' }, ' Dashboard'))
  );
}
function paintHistory() {
  if (!historyHost) return;
  const { id, page, vm } = current();
  const query = historySearch.hidden ? '' : historySearch.value.trim().toLocaleLowerCase('id');
  const rows = historyRows.filter((c) =>
    (c.title || 'Percakapan').toLocaleLowerCase('id').includes(query)
  );
  historyHost.replaceChildren(
    ...(rows.length
      ? rows.map((c) =>
          el(
            'a',
            {
              href: chatRoot(vm) + '/' + idPath(c.id),
              class: 'history-link' + (page === 'chat' && c.id === id ? ' selected' : ''),
              'aria-current': page === 'chat' && c.id === id ? 'page' : null,
              title: c.title
            },
            icon('clock', 14),
            el('span', {}, c.title || 'Percakapan')
          )
        )
      : [el('p', { class: 'history-empty' }, query ? 'Riwayat tidak ditemukan.' : 'Belum ada percakapan')])
  );
}
function searchHistory(open) {
  if (open && narrowScreen.matches) setDrawer(true);
  historySearch.hidden = !open;
  searchButton.setAttribute('aria-expanded', String(open));
  if (open) {
    historySearch.focus();
    historySearch.select();
  } else {
    historySearch.value = '';
    searchButton.focus();
    paintHistory();
  }
}
async function refreshHistory() {
  const { page, vm } = current();
  if (page !== 'chat' || current().speech) return;
  const version = ++historyVersion;
  const rows = await api('/conversations' + scopeQuery(vm));
  if (version === historyVersion && current().vm === vm) {
    historyRows = rows;
    paintHistory();
  }
}
async function fetchProviders() {
  // Managed VMs have their own chat entry and never enter the provider picker.
  const list = (await api('/providers')).filter(p => !p.id.startsWith('gcp-vm-'));
  if (providerCount) {
    const count = list.filter((p) => p.enabled).length;
    providerCount.textContent = count + ' provider aktif';
    providerCount.closest('a').dataset.active = String(count > 0);
  }
  return list;
}
function renderVm(vm) {
  if (!banner || !vmLabel) return;
  const state = vm.cloud_shell ? 'Cloud Shell' : vm.on_gce
    ? vm.fake
      ? 'Simulasi VM'
      : vm.status || 'Compute Engine'
    : 'Server lokal';
  vmLabel.textContent = state;
  vmLabel.closest('a').dataset.state = vm.on_gce && vm.status !== 'RUNNING' ? 'idle' : 'online';
  const seconds = vm.autostop?.seconds_until_stop;
  const warn =
    vm.power_enabled && vm.on_gce && vm.status === 'RUNNING' && seconds != null && seconds <= 300;
  banner.hidden = !warn;
  if (warn)
    banner.replaceChildren(
      el('span', {}, icon('clock'), 'VM akan mati dalam ' + Math.ceil(seconds / 60) + ' menit.'),
      button(
        'Tetap hidupkan',
        null,
        () =>
          guarded(async () => {
            await api('/vm/keepalive', { method: 'POST', body: {} });
            renderVm(await api('/vm'));
          }),
        'small'
      )
    );
}
function navigate() {
  closeNav();
  renderPage();
  main.focus({ preventScroll: true });
  window.scrollTo(0, 0);
}
function settingsPage() {
  const modes = [
    ['system', 'Sistem', 'monitor'],
    ['light', 'Terang', 'sun'],
    ['dark', 'Gelap', 'moon']
  ];
  const options = el('div', { class: 'theme-options' });
  const draw = () => {
    options.replaceChildren(
      ...modes.map(([value, label, glyph]) => {
        const b = button(
          label,
          glyph,
          () => {
            changeTheme(value);
            draw();
          },
          preferredTheme() === value ? 'selected' : ''
        );
        b.setAttribute('aria-pressed', String(preferredTheme() === value));
        return b;
      })
    );
  };
  draw();
  return [
    heading('Pengaturan', 'Atur tampilan dashboard di perangkat ini.'),
    panel('Tema', options),
    auth.enabled
      ? panel(
          'Sesi',
          button('Keluar dari dashboard', 'logout', () =>
            guarded(async () => {
              await api('/auth/logout', { method: 'POST', body: {} });
              login();
            })
          )
        )
      : null
  ];
}
async function renderPage() {
  activeRoute?.abort();
  const control = new AbortController();
  activeRoute = control;
  for (const d of document.querySelectorAll('dialog[open]')) d.close();
  const { page, id, vm, speech } = current();
  const [, , glyph] = nav.find(([key]) => key === page);
  const label = speech ? 'Transkripsi suara' : nav.find(([key]) => key === page)[1];
  document.title = label + ' · ' + (auth.app_name || 'LLM Dashboard');
  crumb.replaceChildren(
    icon('table', 16),
    vm ? el('a', { href: '#instances' }, 'Daftar VM') : el('span', {}, 'Ruang kerja'),
    icon('chevron', 12),
    el('strong', {}, label)
  );
  for (const a of document.querySelectorAll('.nav-link')) {
    if (a.dataset.page === (vm ? 'instances' : page)) a.setAttribute('aria-current', 'page');
    else a.removeAttribute('aria-current');
  }
  historyVersion++;
  historyRows = [];
  historySearch.value = '';
  historySearch.hidden = true;
  searchButton.setAttribute('aria-expanded', 'false');
  historyHost.closest('.history-block').hidden = page !== 'chat' || !!speech;
  mobileNav.querySelector('.nav-create').hidden = page !== 'chat' || !!speech;
  paintHistory();
  if (page === 'chat') guarded(refreshHistory);
  const view = el(
    'div',
    { class: 'page ' + page + '-page' },
    el('p', { class: 'loading' }, 'Memuat ' + label + '…')
  );
  main.replaceChildren(view);
  const ctx = {
    id,
    vm,
    speech,
    chatRoot: chatRoot(vm),
    scope: scopeQuery(vm),
    draftPrefix: vm ? 'vm/' + vm + '/' : '',
    signal: control.signal,
    refreshHistory,
    fetchProviders,
    renderVm,
    rememberChat(id) {
      if (!control.signal.aborted) history.replaceState(null, '', chatRoot(vm) + '/' + idPath(id));
      paintHistory();
    }
  };
  try {
    if (page === 'settings') view.replaceChildren(...settingsPage().filter(Boolean));
    else
      await {
        instances: instancesPage,
        chat: chatPage,
        providers: providerPage,
        specs: specsPage,
        server: serverPage
      }[page](view, ctx);
  } catch (err) {
    if (control.signal.aborted) return;
    view.replaceChildren(
      heading(label, ''),
      panel(
        'Halaman belum bisa dimuat',
        el('p', { class: 'inline-error' }, err.message),
        button('Coba lagi', glyph, navigate)
      )
    );
  }
}
function shell() {
  const session = ++generation;
  clearInterval(vmTimer);
  const sidebar = el('aside', { class: 'sidebar', 'aria-label': 'Panel navigasi' });
  const shade = el('div', { class: 'nav-shade', 'aria-hidden': 'true', onclick: closeNav });
  mobileNav = el(
    'div',
    { class: 'nav-wrap', id: 'menu-dashboard' },
    sidebar,
    shade
  );
  sidebar.append(
    el(
      'div',
      { class: 'sidebar-mast' },
      brand(),
      button('Tutup menu', 'close', closeNav, 'drawer-close icon-only quiet')
    ),
    button('Chat baru', 'plus', newChat, 'nav-create')
  );
  const navLinks = (items, label) =>
    el(
      'nav',
      { class: 'nav-list', 'aria-label': label },
      el('h2', { class: 'nav-caption' }, label),
      items.map(([page, label, glyph]) =>
        el(
          'a',
          { href: '#' + page, class: 'nav-link', 'data-page': page },
          icon(glyph),
          label
        )
      )
    );
  sidebar.append(
    navLinks(nav.slice(0, 5).filter(([page]) => page !== 'chat'), 'Ruang kerja'),
    navLinks(nav.slice(5), 'Konfigurasi')
  );
  sidebar.addEventListener('click', (event) => {
    const link = event.target.closest('a');
    if (link && mobileNav.classList.contains('open')) closeNav();
  });
  historySearch = el('input', {
    type: 'search',
    id: 'history-search',
    class: 'history-search',
    autocomplete: 'off',
    'aria-label': 'Cari percakapan',
    placeholder: 'Cari percakapan…',
    hidden: true,
    oninput: paintHistory,
    onkeydown: (event) => {
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        searchHistory(false);
      }
    }
  });
  searchButton = button(
    'Cari percakapan',
    'search',
    () => searchHistory(historySearch.hidden),
    'icon-only quiet search-toggle'
  );
  searchButton.title = 'Cari percakapan (Ctrl / ⌘ + K)';
  searchButton.setAttribute('aria-controls', 'history-search');
  searchButton.setAttribute('aria-keyshortcuts', 'Control+k Meta+k');
  searchButton.setAttribute('aria-expanded', 'false');
  historyHost = el('div', { class: 'history-list' });
  sidebar.append(
    el(
      'nav',
      { class: 'history-block', 'aria-label': 'Riwayat chat' },
      el(
        'div',
        { class: 'history-title' },
        el('h2', { class: 'nav-caption' }, 'Riwayat chat'),
        searchButton
      ),
      historySearch,
      historyHost
    )
  );
  providerCount = el('span', {});
  sidebar.append(
    el(
      'a',
      { class: 'sidebar-status', href: '#providers' },
      el('span', { class: 'provider-symbol' }, icon('provider', 16)),
      providerCount,
      icon('chevron', 14)
    )
  );
  crumb = el('div', { class: 'breadcrumb' });
  vmLabel = el('span', {}, 'Server');
  themeControl = button(
    'Ganti tema',
    'sun',
    () => {
      changeTheme(document.documentElement.dataset.theme === 'dark' ? 'light' : 'dark');
      if (current().page === 'settings') renderPage();
    },
    'icon-only quiet'
  );
  theme();
  menuButton = button('Buka menu', 'menu', openNav, 'icon-only mobile-toggle');
  menuButton.setAttribute('aria-controls', 'menu-dashboard');
  menuButton.setAttribute('aria-expanded', 'false');
  const top = el(
    'header',
    { class: 'topbar' },
    group(
      menuButton,
      crumb
    ),
    group(
      el(
        'a',
        { href: '#server', class: 'top-status' },
        el('span', { class: 'status-dot' }),
        vmLabel
      ),
      themeControl
    )
  );
  banner = el('div', { class: 'vm-banner', hidden: true });
  main = el('main', { id: 'workspace', tabindex: '-1' });
  root.replaceChildren(
    el(
      'a',
      {
        href: '#workspace',
        class: 'skip-link',
        onclick: (e) => {
          e.preventDefault();
          main.focus();
        }
      },
      'Ke konten utama'
    ),
    el('div', { class: 'layout' }, mobileNav, el('div', { class: 'workspace' }, top, banner, main))
  );
  setDrawer(false);
  const tick = async () => {
    try {
      const vm = await api('/vm');
      if (generation === session) renderVm(vm);
    } catch {}
  };
  vmTimer = setInterval(tick, 30000);
  tick();
  guarded(fetchProviders);
  renderPage();
}
function login() {
  generation++;
  clearChatDrafts();
  document.body.classList.remove('drawer-open');
  clearInterval(vmTimer);
  activeRoute?.abort();
  historyRows = [];
  historyVersion++;
  for (const d of document.querySelectorAll('dialog[open]')) d.close();
  const password = el('input', {
    type: 'password',
    name: 'password',
    autocomplete: 'current-password',
    required: true
  });
  const submit = el('button', { type: 'submit', class: 'btn primary' }, 'Masuk', icon('arrow'));
  const error = el('p', { role: 'alert', class: 'inline-error' });
  const form = el(
    'form',
    {
      class: 'login-card',
      onsubmit: async (e) => {
        e.preventDefault();
        submit.disabled = true;
        error.textContent = '';
        try {
          await api('/auth/login', { method: 'POST', body: { password: password.value } });
          auth = await api('/auth/status');
          shell();
        } catch (err) {
          error.textContent = err.message;
        } finally {
          submit.disabled = false;
        }
      }
    },
    brand(),
    el('h1', {}, 'Masuk ke workspace'),
    field('Password dashboard', password),
    error,
    submit
  );
  root.replaceChildren(el('main', { class: 'login' }, form));
  password.focus();
}
window.addEventListener('session-ended', () => {
  if (!document.querySelector('.login')) login();
});
window.addEventListener('hashchange', () => {
  if (document.querySelector('#workspace')) navigate();
});
document.addEventListener('keydown', (e) => {
  if (!main?.isConnected || e.isComposing || document.querySelector('dialog[open]')) return;
  if (current().page === 'chat' && !current().speech && (e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey && e.key.toLowerCase() === 'k') {
    e.preventDefault();
    searchHistory(true);
    return;
  }
  if (!mobileNav.classList.contains('open')) return;
  if (e.key === 'Escape') closeNav();
  if (e.key === 'Tab') {
    const items = Array.from(mobileNav.querySelectorAll('a, button, input')).filter(
      (node) => !node.hidden && node.getClientRects().length
    );
    const first = items[0];
    const last = items.at(-1);
    if ((e.shiftKey && document.activeElement === first) || (!e.shiftKey && document.activeElement === last)) {
      e.preventDefault();
      (e.shiftKey ? last : first).focus();
    }
  }
});
async function init() {
  try {
    auth = await api('/auth/status');
    auth.authenticated ? shell() : login();
  } catch (err) {
    root.replaceChildren(
      el(
        'main',
        { class: 'login' },
        panel(
          'Dashboard belum terhubung',
          el('p', {}, err.message),
          button('Coba lagi', 'refresh', init)
        )
      )
    );
  }
}
init();
