import {
  el,
  icon,
  button,
  group,
  heading,
  field,
  dialog,
  api,
  guarded,
  notify,
  download,
  store,
  idPath
} from '../ui.js';
import { modelPicker, stream, applyEvent, formatted, textContent } from '../models.js';

import { dictation, transcriptionPage } from '../speech.js';

const samples = [
  [
    'code',
    'Tulis kode',
    'Hitung frekuensi kata di Python.',
    'Tulis fungsi Python untuk menghitung frekuensi kata dan sertakan satu contoh uji.'
  ],
  [
    'logic',
    'Uji logika',
    'Pecahkan teka-teki tiga kotak.',
    'Tiga kotak berlabel apel, jeruk, dan campuran. Semua label salah. Bagaimana menentukan isi setiap kotak dengan mengambil satu buah?'
  ],
  ['text', 'Buat ringkasan', 'Padatkan teks menjadi tiga poin.', 'Ringkas teks berikut dalam tiga poin utama.\n\n']
];
const pendingSaves = new Map();
const draftPrefix = 'llm.dashboard.draft/';
const draftImages = new Map();

export function allowsChatImages(vm) {
  return !vm || vm.task === 'vision' || vm.task === 'image-classification';
}

export function chatContent(text, attachments) {
  if (!attachments.length) return text;
  return [
    ...(text ? [{ type: 'text', text }] : []),
    ...attachments.map(f => ({ type: 'image_url', image_url: { url: f.data } }))
  ];
}

export function discardChatDraft(id = '') {
  draftImages.delete(id);
  try {
    sessionStorage.removeItem(draftPrefix + id);
  } catch {}
}

export function clearChatDrafts() {
  draftImages.clear();
  try {
    for (const key of Object.keys(sessionStorage)) {
      if (key.startsWith(draftPrefix)) sessionStorage.removeItem(key);
    }
  } catch {}
}

function save(p, scope) {
  const payload = JSON.parse(
    JSON.stringify({
      title: p.title,
      provider_id: p.provider_id,
      model: p.model,
      params: p.params,
      messages: p.messages
    })
  );
  const task = (pendingSaves.get(p.id) || Promise.resolve())
    .catch(() => {})
    .then(() => api('/conversations/' + idPath(p.id) + scope, { method: 'PUT', body: payload }));
  pendingSaves.set(p.id, task);
  const done = () => {
    if (pendingSaves.get(p.id) === task) pendingSaves.delete(p.id);
  };
  task.then(done, done);
  return task;
}
function settings(params, apply) {
  const form = el('form', { class: 'stack' });
  const controls = {};
  const add = (key, label, control) => {
    control.value = params[key] ?? '';
    controls[key] = control;
    return field(label, control);
  };
  form.append(
    add(
      'system',
      'System prompt',
      el('textarea', { rows: 3, placeholder: 'Instruksi untuk model…' })
    )
  );
  const fields = [
    ['temperature', 'Temperature', 0, 2, 'any'],
    ['top_p', 'Top P', 0, 1, 'any'],
    ['max_tokens', 'Maksimum token', 1, null, 1],
    ['seed', 'Seed', null, null, 1],
    ['frequency_penalty', 'Frequency penalty', -2, 2, 'any'],
    ['presence_penalty', 'Presence penalty', -2, 2, 'any'],
    ['top_k', 'Top K', 0, null, 1]
  ];
  form.append(
    el(
      'div',
      { class: 'form-grid' },
      fields.map(([key, label, min, max, step]) =>
        add(
          key,
          label,
          el('input', { type: 'number', min, max, step, placeholder: 'Default provider' })
        )
      )
    ),
    add('stop', 'Stop sequence (satu per baris)', el('textarea', { rows: 2 }))
  );
  const extra = el('textarea', { rows: 3, class: 'mono', placeholder: '{}' });
  form.append(add('extra_body', 'Parameter JSON tambahan', extra));
  if (typeof params.extra_body === 'object' && params.extra_body)
    extra.value = JSON.stringify(params.extra_body, null, 2);
  const submit = el('button', { type: 'submit', class: 'btn primary' }, 'Simpan parameter');
  form.append(submit);
  const modal = dialog('Parameter model', form);
  form.addEventListener('submit', (e) => {
    e.preventDefault();
    guarded(async () => {
      const data = {};
      for (const [key, input] of Object.entries(controls)) {
        if (!input.value.trim()) continue;
        data[key] = input.type === 'number' ? input.valueAsNumber : input.value;
      }
      if (data.extra_body) {
        try {
          data.extra_body = JSON.parse(data.extra_body);
        } catch {
          throw new Error('Parameter tambahan harus berisi JSON yang valid.');
        }
        if (
          !data.extra_body ||
          typeof data.extra_body !== 'object' ||
          Array.isArray(data.extra_body)
        )
          throw new Error('Parameter tambahan harus berupa objek JSON.');
      }
      await apply(data);
      modal.close();
    });
  });
}
export async function chatPage(view, ctx) {
  if (ctx.id && pendingSaves.has(ctx.id)) await pendingSaves.get(ctx.id);
  const { scope, signal } = ctx;
  const vm = ctx.vm ? (await api('/cloud/vms', { signal })).deployments.find(r => r.id === ctx.vm) : null;
  if (ctx.vm && !vm) throw new Error('VM ini tidak ditemukan dalam project aktif.');
  if (vm && (vm.task === 'speech') !== ctx.speech) throw new Error('Buka layanan dari kartu VM yang sesuai.');
  if (ctx.speech) return transcriptionPage(view, vm, signal);
  const providers = vm ? [] : await ctx.fetchProviders();
  const singleInput = ['classification', 'image-classification', 'embedding', 'seq2seq'].includes(vm?.task);
  const classifyImage = vm?.task === 'image-classification';
  const allowImages = allowsChatImages(vm);
  const existing = ctx.id ? await api('/conversations/' + idPath(ctx.id) + scope, { signal }) : null;
  if (signal.aborted) return;
  const fixed = vm && { provider_id: 'gcp-vm-' + vm.id, model: vm.model };
  if (vm && existing && (existing.provider_id !== fixed.provider_id || existing.model !== vm.model))
    throw new Error('Percakapan ini berasal dari VM lain.');
  const preference = store.get('model', {});
  const doc = existing || {
    title: 'Percakapan baru', messages: [], params: {},
    ...(fixed || (preference.provider_id?.startsWith('gcp-vm-') ? {} : preference))
  };
  const picker = vm ? null : modelPicker(providers, doc, signal);
  const hasProvider = vm ? vm.status === 'ready' : providers.some((p) => p.enabled);
  function targetModel() {
    if (!hasProvider) throw new Error(vm ? 'Nyalakan VM dari Daftar VM terlebih dahulu.' : 'Aktifkan provider.');
    return fixed || picker.value();
  }
  const draftKey = () => ctx.draftPrefix + (doc.id || '');
  let controller,
    busy = false,
    attachments = allowImages ? draftImages.get(draftKey()) || [] : [],
    loadingImages = 0;
  const stage = el('div', { class: 'chat-transcript', role: 'region', 'aria-label': 'Isi percakapan', tabindex: '0' });
  const input = el('textarea', {
    class: 'chat-input',
    rows: 1,
    'aria-label': 'Pesan',
    placeholder: hasProvider ? 'Tulis pesan untuk model…' : 'Tulis draf pesan…'
  });
  try {
    input.value = sessionStorage.getItem(draftPrefix + draftKey()) || '';
  } catch {}
  function rememberDraft() {
    if (ctx.signal.aborted) return;
    const id = draftKey();
    if (attachments.length) draftImages.set(id, attachments);
    else draftImages.delete(id);
    try {
      if (input.value) sessionStorage.setItem(draftPrefix + id, input.value);
      else sessionStorage.removeItem(draftPrefix + id);
    } catch {}
  }
  const attached = el('div', { class: 'attachment-list' });
  function drawAttachments() {
    attached.replaceChildren(
      ...attachments.map((file, i) =>
        el(
          'span',
          { class: 'file-chip' },
          el('img', { class: 'chat-preview', src: file.data, alt: file.name }),
          el('span', { class: 'file-name', title: file.name }, file.name),
          button(
            'Lepas ' + file.name,
            'close',
            () => {
              attachments.splice(i, 1);
              rememberDraft();
              drawAttachments();
              updateSend();
            },
            'icon-only quiet tiny'
          )
        )
      )
    );
  }
  async function addImages(files) {
    if (busy || signal.aborted || !allowImages) return;
    if (classifyImage && files.length + attachments.length > 1)
      return notify('Gunakan satu gambar per klasifikasi.', true);
    loadingImages++;
    updateSend();
    try {
      for (const f of files) {
        if (!['image/png', 'image/jpeg', 'image/webp', 'image/gif'].includes(f.type)) {
          notify('Gunakan gambar PNG, JPEG, WebP, atau GIF.', true);
          continue;
        }
        const data = await new Promise((resolve, reject) => {
          if (f.size > 20 * 1024 ** 2) return reject(new Error('Gambar terlalu besar. Gunakan gambar di bawah 20 MB.'));
          const reader = new FileReader();
          reader.onload = () => resolve(reader.result);
          reader.onerror = () => reject(new Error('Gagal membaca gambar.'));
          reader.readAsDataURL(f);
        });
        if (signal.aborted) return;
        if (attachments.reduce((n,a) => n + a.data.length, data.length) > 30 * 1024 ** 2)
          throw new Error('Batas lampiran tercapai. Kurangi ukuran gambar.');
        attachments.push({ name: f.name || 'Gambar ' + (attachments.length + 1), data });
        rememberDraft();
        drawAttachments();
      }
    } catch (err) {
      if (!signal.aborted) notify(err.message, true);
    } finally {
      loadingImages--;
      updateSend();
    }
  }
  const file = el('input', {
    type: 'file', accept: 'image/png,image/jpeg,image/webp,image/gif', multiple: true, hidden: true,
    onchange: () => {
      const files = Array.from(file.files);
      file.value = '';
      addImages(files);
    }
  });
  document.addEventListener('paste', e => {
    if (busy || e.defaultPrevented || document.querySelector('dialog[open]') ||
        (e.target !== input && e.target.closest?.('input,textarea,select,[contenteditable]'))) return;
    const { files, items } = e.clipboardData || {};
    const images = (files?.length ? Array.from(files) : Array.from(items || [], item => item.getAsFile()))
      .filter(f => f?.type.startsWith('image/'));
    if (!images.length) return;
    if (!allowImages) return notify('Model VM ini tidak mendukung gambar.', true);
    e.preventDefault();
    input.focus({ preventScroll: true });
    addImages(images);
  }, { signal });
  const attach = button('Lampirkan gambar', 'attach', () => file.click(), 'quiet chat-attach');
  attach.hidden = !allowImages;
  attach.title = 'Lampirkan gambar atau tempel dengan Ctrl+V';
  const voice = dictation(input, signal, updateSend);
  const send = button(
    'Kirim pesan',
    'send',
    () => (busy ? controller?.abort() : guarded(submit)),
    'primary chat-send'
  );
  const status = el('span', { class: 'chat-progress', role: 'status' });
  const keyHint = el('span', { class: 'chat-keys' },
    el('kbd', {}, 'Enter'), 'kirim', el('span', { 'aria-hidden': 'true' }, '·'),
    el('kbd', {}, 'Shift + Enter'), 'baris baru'
  );
  function updateSend() {
    send.disabled = !busy && (!hasProvider || voice.active() || loadingImages > 0 ||
      (classifyImage ? !attachments.length : !input.value.trim() && !attachments.length));
    const label = busy ? 'Model sedang merespons…' : loadingImages ? 'Memuat gambar…'
      : !hasProvider && (input.value || attachments.length) ? (vm ? 'VM belum siap.' : 'Aktifkan provider untuk mengirim.') : '';
    if (status.textContent !== label) status.textContent = label;
    keyHint.hidden = !hasProvider || busy || loadingImages > 0;
  }
  function resizeInput() {
    input.style.height = 'auto';
    input.style.height = input.scrollHeight + 'px';
  }
  input.addEventListener('input', () => {
    rememberDraft();
    resizeInput();
    updateSend();
  });
  function setBusy(value) {
    busy = value;
    attach.disabled = value;
    voice.button.disabled = value;
    if (picker) {
      picker.provider.disabled = value || !hasProvider;
      picker.input.disabled = value || !picker.provider.value;
    }
    send.replaceChildren(el('span', {}, value ? 'Hentikan' : 'Kirim'), icon(value ? 'stop' : 'send', 16));
    send.title = value ? 'Hentikan respons' : 'Kirim pesan';
    send.setAttribute('aria-label', send.title);
    updateSend();
    settingsButton.disabled = value;
    more.disabled = value || !doc.id;
  }
  function drawEmpty() {
    const taskHint = {
      vision: 'Tempel gambar dengan Ctrl+V atau tulis pesan.',
      'image-classification': 'Tempel satu gambar dengan Ctrl+V untuk melihat prediksi kelas.',
      classification: 'Kirim teks untuk melihat prediksi kelas.',
      embedding: 'Kirim teks untuk menghasilkan vektor embedding.',
      seq2seq: 'Masukkan teks sesuai tugas model, misalnya untuk diterjemahkan atau diringkas.'
    }[vm?.task];
    return el(
      'div',
      { class: 'chat-welcome' },
      el('div', { class: 'chat-orbit', 'aria-hidden': 'true' },
        el('img', { src: '/img/orbit.webp', alt: '', draggable: 'false' })
      ),
      el('h2', {}, 'Apa yang ingin Anda uji?'),
      el(
        'p',
        {},
        hasProvider
          ? taskHint || 'Tulis prompt sendiri atau mulai dari salah satu contoh.'
          : vm ? 'VM belum siap. Riwayat tetap dapat dibaca.' : 'Hubungkan provider untuk mulai chat.'
      ),
      hasProvider && (!taskHint || vm.task === 'vision')
        ? el(
            'div',
            { class: 'chat-prompts' },
            samples.map(([glyph, label, hint, text]) =>
              el(
                'button',
                {
                  type: 'button',
                  onclick: () => {
                    input.value = text;
                    input.dispatchEvent(new Event('input'));
                    input.focus({ preventScroll: true });
                    input.setSelectionRange(text.length, text.length);
                  }
                },
                el('span', { class: 'chat-prompt-icon' }, icon(glyph, 18)),
                el('span', { class: 'chat-prompt-copy' },
                  el('strong', {}, label), el('span', {}, hint)
                ),
                icon('arrow', 13)
              )
            )
          )
        : hasProvider ? null : vm ? el('a', { class: 'btn', href: '#instances' }, 'Daftar VM') : el('div', { class: 'actions chat-connect' },
            el('a', { class: 'btn primary', href: '#server' }, icon('server', 16), 'Deploy model ke GCP'),
            el('a', { class: 'btn', href: '#providers' }, icon('provider', 16), 'Hubungkan provider'))
    );
  }
  function replaceMessages() {
    stage.replaceChildren(
      ...(doc.messages.length ? doc.messages.map((m, i) => messageNode(m, i)) : [drawEmpty()])
    );
  }
  function copy(text) {
    guarded(async () => {
      if (navigator.clipboard && window.isSecureContext) await navigator.clipboard.writeText(text);
      else {
        const temp = el('textarea', { class: 'clipboard', value: text });
        document.body.append(temp);
        temp.select();
        const ok = document.execCommand('copy');
        temp.remove();
        if (!ok) throw new Error('Browser tidak dapat menyalin teks.');
      }
      notify('Pesan disalin.');
    });
  }
  function messageNode(m, i) {
    const user = m.role === 'user';
    const title = user ? 'Anda' : m.model || doc.model || 'Model';
    const node = el(
      'article',
      { class: 'message' + (user ? ' user' : '') },
      el(
        'div',
        { class: 'message-title' },
        el('span', { class: 'avatar' }, icon(user ? 'chat' : 'brand', 14)),
        title
      ),
      formatted(m)
    );
    if (!busy) {
      const tools = group(
        button('Salin pesan', 'copy', () => copy(textContent(m.content)), 'icon-only quiet small')
      );
      if (hasProvider && user)
        tools.append(
          button('Edit dan kirim ulang', 'edit', () => editAt(i), 'icon-only quiet small')
        );
      else if (hasProvider && i === doc.messages.length - 1)
        tools.append(
          button(
            'Buat ulang respons',
            'refresh',
            () =>
              guarded(async () => {
                targetModel();
                doc.messages.pop();
                await generate();
              }),
            'icon-only quiet small'
          )
        );
      node.append(tools);
    }
    return node;
  }
  function editAt(i) {
    const m = doc.messages[i];
    const edit = el('textarea', { rows: 5, value: textContent(m.content), required: true });
    const form = el(
      'form',
      { class: 'stack' },
      field('Pesan', edit),
      el('p', { class: 'muted' }, 'Pesan dan respons sesudahnya akan diganti.'),
      el('button', { type: 'submit', class: 'btn primary' }, 'Kirim ulang')
    );
    const modal = dialog('Edit pesan', form);
    form.onsubmit = (e) => {
      e.preventDefault();
      guarded(async () => {
        targetModel();
        const value = edit.value.trim();
        if (!value) return;
        if (Array.isArray(m.content))
          m.content = [
            { type: 'text', text: value },
            ...m.content.filter((p) => p.type !== 'text')
          ];
        else m.content = value;
        doc.messages.splice(i + 1);
        modal.close();
        await generate();
      });
    };
  }
  async function persist() {
    if (doc.id) return save(doc, scope);
    const created = await api('/conversations' + scope, { method: 'POST', body: doc });
    doc.id = created.id;
    if (!ctx.signal.aborted) {
      discardChatDraft(ctx.draftPrefix);
      rememberDraft();
    }
    ctx.rememberChat(doc.id);
    await ctx.refreshHistory();
  }
  async function generate() {
    const target = targetModel();
    Object.assign(doc, target);
    if (!vm) store.set('model', target);
    const history = (singleInput ? doc.messages.slice(-1) : doc.messages)
      .filter((m) => m.role === 'user' || (m.role === 'assistant' && textContent(m.content)))
      .map(({ role, content }) => ({ role, content }));
    if (doc.params.system) history.unshift({ role: 'system', content: doc.params.system });
    const message = { role: 'assistant', content: '', reasoning: '', model: target.model };
    controller = new AbortController();
    const local = controller;
    const abort = () => local.abort();
    ctx.signal.addEventListener('abort', abort, { once: true });
    setBusy(true);
    replaceMessages();
    let raf;
    try {
      await persist();
      if (local.signal.aborted) return;
      doc.messages.push(message);
      const row = messageNode(message, doc.messages.length - 1);
      stage.append(row);
      stage.scrollTop = stage.scrollHeight;
      const update = () => {
        raf = 0;
        const nearBottom = stage.scrollHeight - stage.scrollTop - stage.clientHeight < 80;
        row.querySelector('.response')?.replaceWith(formatted(message));
        if (nearBottom) stage.scrollTop = stage.scrollHeight;
      };
      await stream(
        { ...target, messages: history, params: doc.params, mode: 'chat', ref_id: doc.id },
        local.signal,
        (ev) => {
          applyEvent(message, ev);
          if (!raf) raf = requestAnimationFrame(update);
        }, scope
      );
    } catch (err) {
      if (!doc.messages.includes(message)) doc.messages.push(message);
      message.error = err.name === 'AbortError' ? 'Respons dihentikan.' : err.message;
    } finally {
      cancelAnimationFrame(raf);
      ctx.signal.removeEventListener('abort', abort);
      const atEnd = stage.scrollHeight - stage.scrollTop - stage.clientHeight < 80;
      const readingPosition = stage.scrollTop;
      setBusy(false);
      replaceMessages();
      stage.scrollTop = atEnd ? stage.scrollHeight : readingPosition;
      if (doc.id) await save(doc, scope);
      if (!ctx.signal.aborted && !matchMedia('(pointer: coarse)').matches) input.focus({ preventScroll: true });
    }
  }
  async function submit() {
    if (busy) return;
    if (voice.active()) throw new Error('Hentikan dikte sebelum mengirim.');
    if (classifyImage && !attachments.length) throw new Error('Lampirkan satu gambar untuk diklasifikasikan.');
    if (loadingImages) throw new Error('Tunggu hingga gambar selesai dimuat.');
    const text = input.value.trim();
    if (!text && !attachments.length) {
      input.focus();
      return;
    }
    targetModel();
    const content = chatContent(text, attachments);
    doc.messages.push({ role: 'user', content });
    if (!doc.id) doc.title = (text || 'Percakapan gambar').slice(0, 70);
    input.value = '';
    resizeInput();
    attachments = [];
    rememberDraft();
    drawAttachments();
    await generate();
  }
  input.addEventListener('keydown', (e) => {
    if (hasProvider && e.key === 'Enter' && !e.shiftKey && !e.isComposing) {
      e.preventDefault();
      guarded(submit);
    }
  });
  const settingsButton = button(
    'Parameter',
    'settings',
    () =>
      settings(doc.params, async (data) => {
        doc.params = data;
        if (doc.id) await save(doc, scope);
        notify('Parameter disimpan.');
      }),
    'chat-settings'
  );
  function exportChat(asJson) {
    const md = doc.messages
      .map(
        (m) =>
          '## ' +
          (m.role === 'user' ? 'Anda' : m.model || 'Model') +
          '\n\n' +
          textContent(m.content)
      )
      .join('\n\n');
    download(
      'percakapan.' + (asJson ? 'json' : 'md'),
      asJson ? JSON.stringify(doc, null, 2) : '# ' + doc.title + '\n\n' + md,
      asJson ? 'application/json' : 'text/markdown'
    );
  }
  function actions() {
    const title = el('input', { value: doc.title, required: true, maxlength: 200 });
    const form = el(
      'form',
      { class: 'stack' },
      field('Judul percakapan', title),
      el('button', { type: 'submit', class: 'btn' }, 'Simpan judul')
    );
    const modal = dialog(
      'Kelola percakapan',
      form,
      el('hr'),
      group(
        button('Ekspor JSON', 'export', () => exportChat(true)),
        button('Ekspor Markdown', 'export', () => exportChat(false))
      ),
      doc.id
        ? button(
            'Hapus percakapan',
            'trash',
            () =>
              guarded(async () => {
                if (!confirm('Hapus percakapan ini secara permanen?')) return;
                await api('/conversations/' + idPath(doc.id) + scope, { method: 'DELETE' });
                discardChatDraft(draftKey());
                modal.close();
                await ctx.refreshHistory();
                location.hash = ctx.chatRoot;
              }),
            'danger'
          )
        : null
    );
    form.onsubmit = (e) => {
      e.preventDefault();
      guarded(async () => {
        doc.title = title.value.trim() || 'Percakapan';
        if (doc.id) await save(doc, scope);
        await ctx.refreshHistory();
        modal.close();
      });
    };
  }
  const more = button('Kelola percakapan', null, actions, 'icon-only chat-more');
  more.append(el('span', { 'aria-hidden': 'true' }, '•••'));
  const composer = el(
    'div',
    { class: 'chat-composer' },
    attached,
    input,
    voice.status,
    el('div', { class: 'chat-compose-actions' }, group(file, attach, voice.button, status), group(keyHint, send))
  );
  view.replaceChildren(
    vm ? heading(vm.name, vm.project + ' · ' + vm.zone, el('a', { class: 'btn small', href: '#instances' }, 'Daftar VM'))
      : heading('Chat provider', 'Percakapan dengan provider eksternal.'),
    el(
      'section',
      { class: 'chat-room', 'aria-label': 'Ruang percakapan' },
      el('div', { class: 'chat-toolbar' }, vm
        ? el('div', { class: 'vm-chat-model' }, el('small', {}, hasProvider ? 'Model VM' : 'VM belum siap'), el('strong', { title: vm.model }, vm.model))
        : picker.view, group(singleInput ? null : settingsButton, more)),
      stage,
      el('div', { class: 'chat-composer-wrap' }, composer)
    )
  );
  setBusy(false);
  drawAttachments();
  resizeInput();
  replaceMessages();
  if (doc.messages.length) stage.scrollTop = stage.scrollHeight;
}
