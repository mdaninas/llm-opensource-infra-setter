import {
  api,
  el,
  button,
  group,
  panel,
  heading,
  field,
  opt,
  dialog,
  empty,
  table,
  date,
  num,
  mark,
  idPath,
  guarded,
  notify,
  store
} from '../ui.js';
import { modelPicker } from '../models.js';

const checks = [
  ['none', 'Manual'],
  ['contains', 'Memuat semua kata'],
  ['contains_any', 'Memuat salah satu kata'],
  ['not_contains', 'Tanpa kata tertentu'],
  ['exact', 'Sama persis'],
  ['regex', 'Regex'],
  ['json_valid', 'JSON valid']
];
function suiteEditor(suite, onSaved) {
  const name = el('input', { value: suite?.name || '', required: true }),
    description = el('textarea', { value: suite?.description || '', rows: 2 });
  const cases = el('div', { class: 'stack' }),
    entries = [];
  function appendCase(c = {}) {
    const prompt = el('textarea', { rows: 2, required: true, value: c.prompt || '' });
    const check = el(
      'select',
      {},
      checks.map(([v, k]) => opt(v, k, v === c.check))
    );
    const expected = el('input', { value: c.expected || '' });
    const tags = el('input', { value: c.tags || '' });
    const system = el('textarea', { rows: 2, value: c.system || '' });
    const entry = {
      read: () => ({
        ...c,
        prompt: prompt.value.trim(),
        check: check.value,
        expected: expected.value,
        tags: tags.value,
        system: system.value
      })
    };
    const card = el(
      'div',
      { class: 'case-card stack' },
      el(
        'div',
        { class: 'section-head' },
        el('h3', {}, 'Kasus uji'),
        button(
          'Hapus kasus',
          'trash',
          () => {
            entries.splice(entries.indexOf(entry), 1);
            card.remove();
          },
          'quiet icon-only small'
        )
      ),
      field('Prompt', prompt),
      el(
        'div',
        { class: 'form-grid' },
        field('Pemeriksaan', check),
        field('Jawaban atau pola', expected)
      ),
      el(
        'details',
        {},
        el('summary', {}, 'Opsi kasus'),
        field('Tag', tags),
        field('System prompt khusus', system)
      )
    );
    entries.push(entry);
    cases.append(card);
  }
  for (const c of suite?.cases?.length ? suite.cases : [{}]) appendCase(c);
  const submit = el('button', { type: 'submit', class: 'btn primary' }, 'Simpan suite');
  const form = el(
    'form',
    { class: 'stack' },
    field('Nama suite', name),
    field('Deskripsi', description),
    cases,
    group(
      button('Tambah kasus', 'plus', () => appendCase()),
      submit
    )
  );
  const modal = dialog(suite ? 'Edit suite' : 'Suite baru', form);
  form.onsubmit = (e) => {
    e.preventDefault();
    guarded(async () => {
      submit.disabled = true;
      try {
        const saved = await api('/suites' + (suite ? '/' + idPath(suite.id) : ''), {
          method: suite ? 'PUT' : 'POST',
          body: {
            name: name.value,
            description: description.value,
            cases: entries.map((x) => x.read())
          }
        });
        modal.close();
        await onSaved(saved.id);
        notify('Suite disimpan.');
      } finally {
        submit.disabled = false;
      }
    });
  };
}
export async function batchPage(view, ctx) {
  const [providers, initialSuites, batches] = await Promise.all([
    ctx.fetchProviders(),
    api('/suites', { signal: ctx.signal }),
    api('/batch', { signal: ctx.signal })
  ]);
  if (ctx.signal.aborted) return;
  let suites = initialSuites,
    chosenBatch = '',
    timer = 0,
    detailVersion = 0,
    historyVersion = 0;
  const suiteSelect = el('select', {}),
    blurb = el('p', { class: 'muted' }),
    actions = group();
  const targets = el('div', { class: 'stack' }),
    pickers = [];
  const history = el('div', {}),
    detail = el('div', {});
  const concurrency = el('input', {
    type: 'number',
    min: 1,
    max: 8,
    step: 1,
    value: 2,
    required: true
  });
  const system = el('textarea', { rows: 2 });
  const extra = el('textarea', { rows: 2, placeholder: '{}', class: 'mono' });
  const run = el('button', { type: 'submit', class: 'btn primary' }, 'Jalankan batch');
  function renderSuites(id = suiteSelect.value) {
    suiteSelect.replaceChildren(...suites.map((s) => opt(s.id, s.name, s.id === id)));
    const chosen = suites.find((s) => s.id === suiteSelect.value);
    blurb.textContent = chosen
      ? [chosen.cases.length + ' kasus', chosen.description].filter(Boolean).join(' · ')
      : 'Buat suite untuk memulai uji batch.';
    actions.replaceChildren(
      button('Suite baru', 'plus', () => suiteEditor(null, refreshSuites), 'small')
    );
    if (chosen)
      actions.append(
        button('Edit suite', 'edit', () => suiteEditor(chosen, refreshSuites), 'small'),
        button(
          'Hapus suite',
          'trash',
          () =>
            guarded(async () => {
              if (!confirm('Hapus suite ' + chosen.name + '?')) return;
              await api('/suites/' + idPath(chosen.id), { method: 'DELETE' });
              await refreshSuites();
            }),
          'icon-only quiet small'
        )
      );
    run.disabled = !chosen?.cases.length;
  }
  async function refreshSuites(id) {
    suites = await api('/suites');
    renderSuites(id);
  }
  suiteSelect.onchange = () => renderSuites();
  renderSuites();
  function addTarget() {
    const p = modelPicker(providers, store.get('model', {}), ctx.signal);
    pickers.push(p);
    const row = el(
      'div',
      { class: 'batch-target' },
      p.view,
      button(
        'Hapus target',
        'close',
        () => {
          if (pickers.length === 1) {
            notify('Pilih setidaknya satu target.');
            return;
          }
          row.remove();
          pickers.splice(pickers.indexOf(p), 1);
        },
        'icon-only quiet'
      )
    );
    targets.append(row);
  }
  addTarget();
  const form = el(
    'form',
    { class: 'stack' },
    field('Suite pengujian', suiteSelect),
    blurb,
    actions,
    el('hr'),
    el(
      'div',
      { class: 'section-head' },
      el('h3', {}, 'Model target'),
      button('Tambah target', 'plus', addTarget, 'small')
    ),
    targets,
    el(
      'details',
      {},
      el('summary', {}, 'Opsi eksekusi'),
      el(
        'div',
        { class: 'stack' },
        field('Permintaan paralel', concurrency),
        field('System prompt', system),
        field('Parameter model (JSON)', extra)
      )
    ),
    group(run)
  );
  form.onsubmit = (e) => {
    e.preventDefault();
    guarded(async () => {
      const targetList = pickers.map((p) => p.value());
      let params = {};
      if (extra.value.trim()) {
        try {
          params = JSON.parse(extra.value);
        } catch {
          throw new Error('Parameter model harus berupa JSON yang valid.');
        }
      }
      run.disabled = true;
      try {
        const job = await api('/batch', {
          method: 'POST',
          body: {
            suite_id: suiteSelect.value,
            targets: targetList,
            concurrency: concurrency.valueAsNumber,
            system: system.value,
            params
          }
        });
        await Promise.all([refreshHistory(), showBatch(job.id)]);
        detail.scrollIntoView({ block: 'start', behavior: 'smooth' });
      } finally {
        renderSuites();
      }
    });
  };
  function renderHistory(rows) {
    history.replaceChildren(
      table(
        ['Suite', 'Mulai', 'Selesai', 'Status', ''],
        rows.map((b) => [
          b.suite_name,
          date(b.created_at),
          b.completed + ' / ' + b.total,
          mark(b.status),
          button('Lihat hasil', null, () => guarded(() => showBatch(b.id)), 'small')
        ]),
        'Belum ada batch yang dijalankan.'
      )
    );
  }
  async function refreshHistory() {
    const version = ++historyVersion;
    const rows = await api('/batch', { signal: ctx.signal });
    if (version === historyVersion) renderHistory(rows);
  }
  function inspect(result) {
    const rating = el(
      'select',
      {},
      opt('', 'Belum dinilai', result.rating == null),
      [1, 2, 3, 4, 5].map((n) => opt(n, n, n === result.rating))
    );
    const pass = el(
      'select',
      {},
      opt('', 'Belum diperiksa', result.passed == null),
      opt('yes', 'Lulus', result.passed === true),
      opt('no', 'Gagal', result.passed === false)
    );
    const submit = el('button', { type: 'submit', class: 'btn primary' }, 'Simpan penilaian');
    const form = el(
      'form',
      { class: 'stack' },
      el('div', { class: 'form-grid' }, field('Rating', rating), field('Hasil', pass)),
      submit
    );
    const modal = dialog(
      result.model,
      el('h3', {}, 'Prompt'),
      el('p', { class: 'plain-text' }, result.prompt),
      result.expected
        ? el(
            'div',
            {},
            el('h3', {}, 'Jawaban atau pola'),
            el('p', { class: 'plain-text' }, result.expected)
          )
        : null,
      el('h3', {}, 'Respons'),
      el('div', { class: 'result-output plain-text' }, result.error || result.output || '—'),
      form
    );
    form.onsubmit = (e) => {
      e.preventDefault();
      guarded(async () => {
        submit.disabled = true;
        try {
          await api('/batch/results/' + idPath(result.id), {
            method: 'PATCH',
            body: {
              rating: rating.value ? Number(rating.value) : null,
              passed: pass.value ? pass.value === 'yes' : null
            }
          });
          modal.close();
          await showBatch(result.batch_id);
        } finally {
          submit.disabled = false;
        }
      });
    };
  }
  async function showBatch(id) {
    clearTimeout(timer);
    const version = ++detailVersion;
    chosenBatch = id;
    const b = await api('/batch/' + idPath(id), { signal: ctx.signal });
    if (version !== detailVersion || ctx.signal.aborted) return;
    const controls = group(
      el(
        'a',
        { class: 'btn small', href: '/api/batch/' + idPath(id) + '/export.csv', download: '' },
        'Ekspor CSV'
      )
    );
    if (b.status === 'running')
      controls.append(
        button(
          'Batalkan',
          'stop',
          () =>
            guarded(async () => {
              await api('/batch/' + idPath(id) + '/cancel', { method: 'POST', body: {} });
              await Promise.all([showBatch(id), refreshHistory()]);
            }),
          'small'
        )
      );
    else
      controls.append(
        button(
          'Hapus batch',
          'trash',
          () =>
            guarded(async () => {
              if (!confirm('Hapus batch beserta hasilnya?')) return;
              await api('/batch/' + idPath(id), { method: 'DELETE' });
              chosenBatch = '';
              detailVersion++;
              detail.replaceChildren();
              await refreshHistory();
            }),
          'small danger'
        )
      );
    const progress = el('progress', {
      max: b.total || 1,
      value: b.completed,
      'aria-label': 'Progres batch'
    });
    const results = b.results.map((r) => [
      String(r.case_index + 1),
      r.model,
      r.error ? 'Error' : r.passed == null ? 'Manual' : r.passed ? 'Lulus' : 'Gagal',
      num(r.rating, 0),
      num(r.latency_ms, 0),
      button('Tinjau', null, () => inspect(r), 'small')
    ]);
    detail.replaceChildren(
      el(
        'section',
        { class: 'panel stack' },
        el('div', { class: 'section-head' }, el('h2', {}, b.suite_name), controls),
        el(
          'div',
          { class: 'progress-row' },
          progress,
          el('span', {}, b.completed + ' / ' + b.total + ' · ' + b.status)
        ),
        table(
          ['Kasus', 'Model', 'Hasil', 'Rating', 'Latensi (ms)', ''],
          results,
          'Menunggu hasil kasus.'
        )
      )
    );
    if (b.status === 'running')
      timer = setTimeout(() => {
        if (chosenBatch === id)
          guarded(async () => {
            await Promise.all([showBatch(id), refreshHistory()]);
          });
      }, 1800);
  }
  ctx.signal.addEventListener('abort', () => clearTimeout(timer), { once: true });
  renderHistory(batches);
  view.replaceChildren(
    heading('Uji batch', 'Jalankan satu suite ke beberapa model dan tinjau hasil setiap kasus.'),
    panel('Konfigurasi batch', form),
    panel('Riwayat batch', history),
    detail
  );
  if (batches.length) await showBatch(batches[0].id);
}
