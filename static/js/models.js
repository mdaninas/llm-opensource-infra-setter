import { api, request, el, field, opt, idPath, num, icon, button, dialog } from './ui.js';

const catalog = new Map();
export function clearCatalog() {
  catalog.clear();
}
export function modelPicker(providers, selected = {}, signal) {
  const active = providers.filter((p) => p.enabled);
  const provider = el(
    'select',
    { 'aria-label': 'Provider' },
    active.length ? null : opt('', 'Pilih provider'),
    active.map((p) => opt(p.id, p.name, p.id === selected.provider_id))
  );
  const input = el('input', {
    type: 'text',
    placeholder: 'Masukkan ID model',
    autocomplete: 'off',
    spellcheck: 'false',
    required: true,
    'aria-label': 'Model'
  });
  const browse = button('Cari model', 'search', openCatalog, 'icon-only browse-model');
  browse.setAttribute('aria-haspopup', 'dialog');
  const modelField = el('div', { class: 'model-entry' }, field('Model', input), browse);
  const view = el('div', { class: 'model-picker' }, field('Provider', provider), modelField);
  let models = [], loading = false, error = '', revision = 0, redraw;
  let edited = false;
  input.addEventListener('input', () => { edited = true; });

  function openCatalog() {
    if (input.disabled) return;
    const search = el('input', {
      type: 'search', placeholder: 'Cari atau masukkan ID model…',
      'aria-label': 'Cari ID model', autocomplete: 'off', spellcheck: 'false'
    });
    const status = el('p', { class: 'model-count', role: 'status' });
    const results = el('div', { class: 'model-results' });
    const modal = dialog('Pilih model', search, status, results);
    modal.classList.add('model-dialog');
    let limit = 40;
    const select = (id) => {
      input.value = id;
      input.dispatchEvent(new Event('input', { bubbles: true }));
      input.dispatchEvent(new Event('change', { bubbles: true }));
      modal.close();
    };
    function draw() {
      const term = search.value.trim();
      const query = term.toLowerCase();
      const matches = models.filter((id) => id.toLowerCase().includes(query));
      const visible = matches.slice(0, limit);
      const name = provider.selectedOptions[0]?.textContent || 'Provider';
      const count = matches.length + ' model' + (term ? ' cocok' : ' tersedia');
      const state = loading ? ' · Memuat katalog…' : error ? ' · Katalog daring tidak tersedia' : '';
      status.textContent = name + ' · ' + count + state;
      status.title = error;
      results.replaceChildren(...visible.map((id) => el(
        'button', {
          type: 'button', class: 'model-row', 'aria-pressed': String(id === input.value),
          onclick: () => select(id)
        },
        el('span', {}, id), id === input.value ? icon('check', 16) : null
      )));
      if (matches.length > visible.length) {
        results.append(button('Tampilkan lebih banyak', null, () => {
          const firstNew = visible.length;
          limit += 40;
          draw();
          results.children[firstNew]?.focus();
        }, 'quiet'));
      }
      if (term && !models.includes(term)) {
        results.append(el('button', { type: 'button', class: 'model-row custom-model', onclick: () => select(term) },
          icon('plus', 15), el('span', {}, 'Gunakan ID “' + term + '”')));
      } else if (!visible.length && !loading) {
        results.append(el('p', { class: 'empty' }, 'Masukkan ID model di kolom pencarian untuk menggunakannya.'));
      }
    }
    redraw = draw;
    search.oninput = () => { limit = 40; draw(); };
    search.onkeydown = (event) => {
      if (event.key === 'ArrowDown') {
        event.preventDefault();
        results.querySelector('button')?.focus();
      } else if (event.key === 'Enter') {
        event.preventDefault();
        results.querySelector('button')?.click();
      }
    };
    modal.addEventListener('close', () => { redraw = null; }, { once: true });
    draw();
    search.focus();
  }

  const fill = async (initial = '') => {
    const current = ++revision;
    const id = provider.value;
    const p = active.find((item) => item.id === id);
    models = p?.models || [];
    loading = !!p && !p.managed;
    error = '';
    edited = false;
    input.disabled = !p;
    input.readOnly = !!p?.managed;
    browse.hidden = !!p?.managed;
    input.value = (p?.managed ? models[0] : initial || models[0]) || '';
    if (!p || p.managed) return;
    let pending = catalog.get(id);
    if (!pending) {
      pending = api('/providers/' + idPath(id) + '/models');
      catalog.set(id, pending);
    }
    try {
      const result = await pending;
      if (result.error && catalog.get(id) === pending) catalog.delete(id);
      if (signal?.aborted || revision !== current) return;
      models = result.models || models;
      error = result.error || '';
      if (!input.value && !edited) input.value = models[0] || '';
    } catch (err) {
      if (catalog.get(id) === pending) catalog.delete(id);
      if (signal?.aborted || revision !== current) return;
      error = err.message;
    }
    loading = false;
    redraw?.();
  };
  provider.addEventListener('change', () => fill());
  fill(active.some((p) => p.id === selected.provider_id) ? selected.model : '');
  return {
    view,
    provider,
    input,
    value() {
      if (!provider.value) throw new Error('Aktifkan provider di halaman Provider.');
      if (!input.value.trim()) {
        input.focus();
        throw new Error('Masukkan ID model.');
      }
      return { provider_id: provider.value, model: input.value.trim() };
    }
  };
}
export async function stream(payload, signal, receive) {
  const res = await request('/chat/stream', { method: 'POST', body: payload, signal });
  const reader = res.body.pipeThrough(new TextDecoderStream()).getReader();
  let buffer = '',
    terminal = false;
  const parse = (frame) => {
    const lines = frame
      .split(/\r?\n/)
      .filter((line) => line.startsWith('data:'))
      .map((line) => line.slice(5).trimStart());
    if (!lines.length) return;
    const event = JSON.parse(lines.join('\n'));
    terminal ||= event.type === 'done' || event.type === 'error';
    receive(event);
  };
  try {
    while (!terminal) {
      const { value, done } = await reader.read();
      buffer += value || '';
      let boundary;
      while ((boundary = /\r?\n\r?\n/.exec(buffer))) {
        parse(buffer.slice(0, boundary.index));
        buffer = buffer.slice(boundary.index + boundary[0].length);
      }
      if (done) {
        if (buffer.trim()) parse(buffer);
        if (!terminal) throw new Error('Koneksi terputus sebelum model selesai merespons.');
        break;
      }
    }
  } finally {
    reader.releaseLock();
  }
}
export function applyEvent(message, event) {
  if (event.type === 'delta') {
    message.content += event.content || '';
    message.reasoning += event.reasoning || '';
  } else if (event.type === 'done') {
    message.content = event.content ?? message.content;
    message.reasoning = event.reasoning ?? message.reasoning;
  } else if (event.type === 'error') message.error = event.message || 'Permintaan gagal.';
  if (event.metrics) message.metrics = event.metrics;
}
export const textContent = (content) =>
  Array.isArray(content)
    ? content
        .filter((part) => part.type === 'text')
        .map((part) => part.text)
        .join('\n')
    : String(content ?? '');
export function formatted(message) {
  const node = el('div', { class: 'response' });
  if (message.role === 'user') {
    node.append(el('div', { class: 'plain-text' }, textContent(message.content)));
    for (const part of Array.isArray(message.content) ? message.content : []) {
      if (
        part.type === 'image_url' &&
        /^data:image\/(png|jpeg|webp|gif);base64,/i.test(part.image_url?.url)
      ) {
        node.append(
          el('img', { class: 'attached', src: part.image_url.url, alt: 'Lampiran gambar' })
        );
      }
    }
    return node;
  }
  const notes = [message.reasoning || ''];
  const answer = textContent(message.content)
    .replace(/<think>([\s\S]*?)(?:<\/think>|$)/gi, (_, value) => {
      notes.push(value);
      return '';
    })
    .trim();
  const reasoning = notes.filter(Boolean).join('\n');
  if (reasoning)
    node.append(
      el(
        'details',
        { class: 'reasoning' },
        el('summary', {}, 'Penalaran model'),
        el('div', { class: 'plain-text' }, reasoning)
      )
    );
  if (answer && window.marked && window.DOMPurify) {
    const md = el('div', { class: 'markdown' });
    md.innerHTML = window.DOMPurify.sanitize(window.marked.parse(answer), {
      ALLOWED_TAGS: [
        'p',
        'br',
        'hr',
        'h1',
        'h2',
        'h3',
        'h4',
        'h5',
        'h6',
        'a',
        'strong',
        'em',
        'del',
        's',
        'ul',
        'ol',
        'li',
        'pre',
        'code',
        'blockquote',
        'table',
        'thead',
        'tbody',
        'tr',
        'th',
        'td'
      ],
      ALLOWED_ATTR: ['href', 'title', 'class', 'start', 'align']
    });
    for (const a of md.querySelectorAll('a')) {
      a.rel = 'noopener noreferrer';
      a.target = '_blank';
    }
    for (const code of md.querySelectorAll('pre code')) window.hljs?.highlightElement(code);
    node.append(md);
  } else if (answer) node.append(el('div', { class: 'plain-text' }, answer));
  if (message.error) node.append(el('p', { class: 'inline-error' }, message.error));
  if (message.metrics) {
    const m = message.metrics;
    const data = [
      m.ttft_ms != null && 'TTFT ' + num(m.ttft_ms / 1000, 2) + ' s',
      m.latency_ms != null && num(m.latency_ms / 1000, 2) + ' s total',
      m.completion_tokens != null &&
        (m.usage_estimated ? '≈ ' : '') + num(m.completion_tokens, 0) + ' token keluaran',
      m.tokens_per_sec != null && num(m.tokens_per_sec) + ' tok/s'
    ].filter(Boolean);
    if (data.length)
      node.append(el('div', { class: 'message-metrics' }, icon('metrics', 14), data.join(' · ')));
  }
  return node;
}
