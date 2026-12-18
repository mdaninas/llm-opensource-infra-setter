const art = {
  brand: '<path d="m2.5 15 6-9 4 6-5 7M11 17l6-10 4.5 7-3 4.5" stroke-width="2.7"/>',
  search: '<circle cx="10.5" cy="10.5" r="6.5"/><path d="m16 16 5 5"/>',
  external: '<path d="M13 4h7v7m0-7L10 14M10 5H5a2 2 0 0 0-2 2v12a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-5"/>',
  alert: '<circle cx="12" cy="12" r="9"/><path d="M12 7v6m0 3h.01"/>',
  chat: '<path d="M21 11.5a8.5 8.5 0 0 1-8.5 8.5H5l-3 2 1.7-6.2A8.5 8.5 0 1 1 21 11.5Z"/><path d="M7.5 10h9M7.5 14h6"/>',
  arena: '<path d="m3 4 15 15m-4 0 5-5M4 3l4 1-4 4-1-4ZM14 8l5-5 2 1-1 4-3 3M4 15l5 5m-1-4-5 5"/>',
  batch:
    '<rect x="4" y="3" width="16" height="18" rx="2"/><path d="m7 8 1 1 2-2m2 1h5M7 13h2m3 0h5M7 17h2m3 0h5"/>',
  metrics: '<path d="M3 3v17h18M7 15v-4m5 4V7m5 8v-6"/>',
  provider: '<path d="m13 6 3-3m2 8 3-3M9 6l9 9m-2-2-4 4a4.2 4.2 0 0 1-6-6l4-4M7 17l-4 4"/>',
  server:
    '<rect x="3" y="3" width="18" height="7" rx="2"/><rect x="3" y="14" width="18" height="7" rx="2"/><path d="M7 6.5h.1M7 17.5h.1M12 6.5h5m-5 11h5"/>',
  settings:
    '<path d="M3 6h7m4 0h7M3 12h12m4 0h2M3 18h4m4 0h10"/><circle cx="12" cy="6" r="2"/><circle cx="17" cy="12" r="2"/><circle cx="9" cy="18" r="2"/>',
  plus: '<path d="M12 5v14M5 12h14"/>',
  close: '<path d="m6 6 12 12M18 6 6 18"/>',
  send: '<path d="M12 19V5m-6 6 6-6 6 6"/>',
  stop: '<rect x="6" y="6" width="12" height="12" rx="2"/>',
  mic: '<rect x="9" y="2" width="6" height="13" rx="3"/><path d="M5 10v2a7 7 0 0 0 14 0v-2M12 19v3M9 22h6"/>',
  attach: '<path d="m8 14 7-7a2 2 0 0 1 3 3l-9 9a4 4 0 0 1-6-6L13 3"/>',
  chevron: '<path d="m9 18 6-6-6-6"/>',
  menu: '<path d="M3 6h18M3 12h18M3 18h18"/>',
  addchat: '<path d="M13 3H5a2 2 0 0 0-2 2v13l4-3h6M17 7v8m-4-4h8"/>',
  sun: '<circle cx="12" cy="12" r="4"/><path d="M12 2v2m0 16v2M2 12h2m16 0h2M5 5l1.5 1.5m11 11L19 19M5 19l1.5-1.5m11-11L19 5"/>',
  moon: '<path d="M20.5 14A9 9 0 0 1 10 3a9 9 0 1 0 10.5 11Z"/>',
  monitor: '<rect x="2.5" y="4" width="19" height="13" rx="2"/><path d="M12 17v4m-4 0h8"/>',
  refresh: '<path d="M20 5v6h-6M4 19v-6h6M5.5 8a7 7 0 0 1 12-2l2.5 4M4 14l2.5 4a7 7 0 0 0 12-2"/>',
  copy: '<rect x="8" y="8" width="12" height="13" rx="2"/><path d="M16 8V5a2 2 0 0 0-2-2H5a2 2 0 0 0-2 2v9a2 2 0 0 0 2 2h3"/>',
  edit: '<path d="m14 5 5 5M4 20l5-1L21 7l-5-5L4 14v6Z"/>',
  trash: '<path d="M3 6h18M9 6V3h6v3M6 6l1 15h10l1-15M10 10v7m4-7v7"/>',
  export: '<path d="M12 3v12m-5-5 5 5 5-5M4 16v4h16v-4"/>',
  code: '<path d="m7 7-5 5 5 5m10-10 5 5-5 5m-4-14-2 18"/>',
  logic:
    '<path d="M4 6h5m6 0h5M4 18h5m6 0h5m-8-9v6"/><circle cx="12" cy="6" r="3"/><circle cx="12" cy="18" r="3"/>',
  text: '<path d="M3 5h18M3 10h14M3 15h18M3 20h9"/>',
  clock: '<circle cx="12" cy="12" r="9"/><path d="M12 6v6l4 3"/>',
  arrow: '<path d="M4 12h15m-6-6 6 6-6 6"/>',
  folder: '<path d="M3 6a2 2 0 0 1 2-2h4l2 3h8a2 2 0 0 1 2 2v10H3Z"/>',
  play: '<path d="m7 4 13 8-13 8Z"/>',
  check: '<path d="m4 12 5 5L20 6"/>',
  logout: '<path d="M10 3H4v18h6m-1-9h12m-4-4 4 4-4 4"/>',
  table: '<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M3 9h18m-12 0v11"/>',
  power: '<path d="M12 2v10M7 5a8 8 0 1 0 10 0"/>',
  gpu: '<rect x="5" y="5" width="14" height="14" rx="2"/><rect x="9" y="9" width="6" height="6"/><path d="M8 2v3m4-3v3m4-3v3M2 8h3m-3 4h3m-3 4h3m14-8h3m-3 4h3m-3 4h3M8 19v3m4-3v3m4-3v3"/>'
};
export function icon(name, size = 18) {
  const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  Object.entries({
    width: size,
    height: size,
    viewBox: '0 0 24 24',
    fill: 'none',
    stroke: 'currentColor',
    'stroke-width': '1.65',
    'stroke-linecap': 'round',
    'stroke-linejoin': 'round',
    'aria-hidden': 'true'
  }).forEach(([k, v]) => svg.setAttribute(k, v));
  svg.innerHTML = art[name] || '';
  return svg;
}
export function el(tag, attrs = {}, ...children) {
  const node = document.createElement(tag);
  for (const [key, value] of Object.entries(attrs)) {
    if (key.startsWith('on')) node.addEventListener(key.slice(2), value);
    else if (key === 'class') node.className = value;
    else if (key === 'value') node.value = value ?? '';
    else if (value === true) node.setAttribute(key, '');
    else if (value !== false && value != null) node.setAttribute(key, value);
  }
  node.append(...children.flat(Infinity).filter((v) => v != null));
  return node;
}
export const group = (...nodes) => el('div', { class: 'actions' }, ...nodes);
export function button(label, glyph, action, kind = '') {
  return el(
    'button',
    { type: 'button', class: 'btn ' + kind, title: label, 'aria-label': label, onclick: action },
    glyph ? icon(glyph) : null,
    kind.includes('icon-only') ? null : label
  );
}
export const field = (label, control, hint) =>
  el(
    'label',
    { class: 'field' },
    el('span', {}, label),
    control,
    hint ? el('small', {}, hint) : null
  );
export const opt = (value, label, selected = false) => el('option', { value, selected }, label);
export const panel = (title, ...body) =>
  el('section', { class: 'panel' }, el('h2', {}, title), ...body);
export const heading = (text, description, ...actions) =>
  el(
    'header',
    { class: 'page-heading' },
    el('div', {}, el('h1', {}, text), description ? el('p', {}, description) : null),
    group(...actions)
  );
export const empty = (message) => el('p', { class: 'empty' }, message);
export const idPath = (id) => encodeURIComponent(id);
export function notify(message, error = false) {
  const note = el(
    'div',
    { class: 'notice' + (error ? ' error' : ''), role: error ? 'alert' : 'status' },
    icon(error ? 'alert' : 'check', 16),
    String(message)
  );
  const modal = document.querySelector('dialog[open]');
  const host = modal?.querySelector('.dialog-notices') || document.querySelector('#notices');
  host.append(note);
  setTimeout(() => note.remove(), error ? 8000 : 3500);
}
export async function guarded(fn) {
  try {
    return await fn();
  } catch (err) {
    if (err.name !== 'AbortError') notify(err.message || String(err), true);
  }
}
export async function request(path, { method = 'GET', body, signal } = {}) {
  const res = await fetch('/api' + path, {
    method,
    signal,
    headers: body === undefined ? {} : { 'Content-Type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body)
  });
  if (res.status === 401 && !path.startsWith('/auth/'))
    window.dispatchEvent(new Event('session-ended'));
  if (!res.ok) {
    const raw = await res.text();
    let error;
    try {
      error = JSON.parse(raw).error;
    } catch {}
    throw new Error(error || raw.slice(0, 300) || 'HTTP ' + res.status);
  }
  return res;
}
export const api = async (path, options) => (await request(path, options)).json();
export const store = {
  get(key, fallback = '') {
    try {
      return JSON.parse(localStorage.getItem('llmdash.' + key)) ?? fallback;
    } catch {
      return fallback;
    }
  },
  set(key, value) {
    try {
      localStorage.setItem('llmdash.' + key, JSON.stringify(value));
    } catch {}
  }
};
export function date(value) {
  return value
    ? new Date(value * 1000).toLocaleString('id-ID', {
        day: '2-digit',
        month: 'short',
        hour: '2-digit',
        minute: '2-digit'
      })
    : '—';
}
export function num(value, digits = 1) {
  return value == null || !Number.isFinite(Number(value))
    ? '—'
    : Number(value).toLocaleString('id-ID', { maximumFractionDigits: digits });
}
export function dialog(title, ...children) {
  const modal = el('dialog', { class: 'dialog' });
  modal.setAttribute('aria-label', title);
  modal.append(
    el(
      'div',
      { class: 'dialog-head' },
      el('h2', {}, title),
      button('Tutup', 'close', () => modal.close(), 'icon-only quiet')
    ),
    ...children.filter((node) => node != null),
    el('div', { class: 'dialog-notices' })
  );
  modal.addEventListener('close', () => modal.remove(), { once: true });
  document.body.append(modal);
  modal.showModal();
  return modal;
}
export function table(headers, rows, none = 'Belum ada data.') {
  if (!rows.length) return empty(none);
  return el(
    'div',
    { class: 'table-scroll' },
    el(
      'table',
      {},
      el(
        'thead',
        {},
        el(
          'tr',
          {},
          headers.map((h) => el('th', { scope: 'col' }, h))
        )
      ),
      el(
        'tbody',
        {},
        rows.map((row) =>
          el(
            'tr',
            {},
            row.map((cell) => el('td', {}, cell))
          )
        )
      )
    )
  );
}
export function download(name, value, mime) {
  const url = URL.createObjectURL(new Blob([value], { type: mime }));
  const a = el('a', { href: url, download: name });
  document.body.append(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}
export const mark = (value) => el('span', { class: 'pill' }, String(value ?? '—'));
export function httpLink(value, label) {
  try {
    const url = new URL(value);
    if (['http:', 'https:'].includes(url.protocol))
      return el('a', { href: url.href, target: '_blank', rel: 'noopener noreferrer' }, label);
  } catch {}
  return null;
}
