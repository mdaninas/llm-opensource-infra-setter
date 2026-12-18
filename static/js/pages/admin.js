import {
  api,
  el,
  icon,
  button,
  group,
  panel,
  heading,
  field,
  opt,
  dialog,
  table,
  date,
  num,
  mark,
  guarded,
  notify,
  idPath,
  empty,
  httpLink
} from '../ui.js';
import { clearCatalog } from '../models.js';
import { cloudModels, useCloudModel } from './cloud.js';
import { computeModels } from './compute.js';

export async function providerPage(view, ctx) {
  let rows = await ctx.fetchProviders();
  const cards = el('div', { class: 'provider-grid' });
  async function refresh() {
    clearCatalog();
    rows = await ctx.fetchProviders();
    paint();
  }
  function tokenLink() {
    return el('a', {
      class: 'token-link', href: 'https://huggingface.co/settings/tokens',
      target: '_blank', rel: 'noopener noreferrer'
    }, 'Buat token Hugging Face', icon('external', 13));
  }
  function connectHuggingFace(p) {
    const token = el('input', {
      type: 'password', required: true, autocomplete: 'new-password', placeholder: 'hf_…'
    });
    const save = el('button', { type: 'submit', class: 'btn primary' }, 'Simpan dan aktifkan');
    const form = el('form', { class: 'stack' },
      field('Token Hugging Face', token, 'Gunakan token dengan izin “Make calls to Inference Providers”.'),
      tokenLink(), save);
    const modal = dialog('Hubungkan Hugging Face', form);
    token.focus();
    form.onsubmit = (event) => {
      event.preventDefault();
      if (save.disabled) return;
      guarded(async () => {
        if (!token.value.trim()) throw new Error('Masukkan token Hugging Face.');
        save.disabled = true;
        try {
          await api('/providers/' + idPath(p.id), {
            method: 'PUT', body: { api_key: token.value.trim(), enabled: true }
          });
          token.value = '';
          modal.close();
          await refresh();
          notify('Hugging Face aktif. Pilih model di Chat.');
        } finally {
          save.disabled = false;
        }
      });
    };
  }
  function editor(p) {
    const name = el('input', {
      required: true,
      value: p?.name || '',
      placeholder: 'Nama provider'
    });
    const url = el('input', {
      type: 'url',
      required: true,
      value: p?.base_url || '',
      placeholder: 'https://model.example.org/v1',
      readOnly: !!p?.builtin
    });
    const key = el('input', {
      type: 'password',
      autocomplete: 'new-password',
      placeholder: p?.has_key ? 'Biarkan kosong untuk mempertahankan key' : 'Opsional'
    });
    const clear = el('input', { type: 'checkbox' });
    const models = el('textarea', { rows: 3, value: (p?.models || []).join('\n'), class: 'mono' });
    const enabled = el('input', { type: 'checkbox', checked: p?.enabled ?? true });
    const usage = el('input', { type: 'checkbox', checked: p?.use_stream_usage ?? true });
    const headers = el('textarea', { rows: 2, placeholder: '{}', class: 'mono' });
    const submit = el('button', { type: 'submit', class: 'btn primary' }, 'Simpan provider');
    const form = el(
      'form',
      { class: 'stack' },
      field('Nama', name),
      field(
        'Base URL',
        url,
        p?.builtin ? 'Diatur melalui environment server.' : 'Sertakan prefiks API, misalnya /v1.'
      ),
      field(p?.id === 'huggingface' ? 'Token Hugging Face' : 'API key', key),
      p?.id === 'huggingface' ? tokenLink() : null,
      p?.has_key ? el('label', { class: 'check' }, clear, 'Hapus API key yang disimpan') : null,
      field('ID model manual (satu per baris)', models),
      el('label', { class: 'check' }, enabled, 'Provider aktif'),
      el(
        'details',
        {},
        el('summary', {}, 'Opsi lanjutan'),
        el(
          'div',
          { class: 'stack' },
          el('label', { class: 'check' }, usage, 'Minta penggunaan token saat streaming'),
          field(
            'Ganti header tambahan (JSON)',
            headers,
            'Kosongkan untuk mempertahankan konfigurasi.'
          )
        )
      ),
      submit
    );
    const modal = dialog(p ? 'Edit provider' : 'Tambah provider', form);
    form.onsubmit = (e) => {
      e.preventDefault();
      guarded(async () => {
        const body = {
          name: name.value,
          base_url: url.value.trim(),
          models: models.value
            .split(/[,\n]/)
            .map((m) => m.trim())
            .filter(Boolean),
          enabled: enabled.checked,
          use_stream_usage: usage.checked
        };
        if (key.value || clear.checked) body.api_key = clear.checked ? '' : key.value;
        if (headers.value.trim()) {
          try {
            body.extra_headers = JSON.parse(headers.value);
          } catch {
            throw new Error('Header tambahan harus berupa objek JSON.');
          }
        }
        submit.disabled = true;
        try {
          await api('/providers' + (p ? '/' + idPath(p.id) : ''), {
            method: p ? 'PUT' : 'POST',
            body
          });
          modal.close();
          await refresh();
          notify('Provider disimpan.');
        } finally {
          submit.disabled = false;
        }
      });
    };
  }
  function paint() {
    cards.replaceChildren(
      ...rows.map((p) => {
        const info = el('p', { class: 'provider-test', 'aria-live': 'polite' });
        const test = button(
          'Tes koneksi',
          'play',
          () =>
            guarded(async () => {
              test.disabled = true;
              info.textContent = 'Memeriksa koneksi…';
              try {
                const r = await api('/providers/' + idPath(p.id) + '/test', {
                  method: 'POST',
                  body: {},
                  signal: ctx.signal
                });
                info.className = 'provider-test ' + (r.ok ? 'success-text' : 'inline-error');
                info.textContent = r.ok
                  ? 'Terhubung · ' + r.remote_count + ' model ditemukan'
                  : r.error || 'Koneksi gagal.';
              } catch (err) {
                info.className = 'provider-test inline-error';
                info.textContent = err.message;
              } finally {
                test.disabled = false;
              }
            }),
          'small'
        );
        const controls = group();
        if (p.managed) {
          if (p.enabled && p.models.length)
            controls.append(button('Pakai di Chat', 'chat', () => useCloudModel(p.id, p.models[0]), 'small primary'));
          controls.append(el('a', { class: 'btn small', href: '#server' }, icon('server', 15), 'Kelola deployment'));
        } else if (p.id === 'huggingface' && !p.has_key) {
          controls.append(button('Hubungkan', 'provider', () => connectHuggingFace(p), 'small primary'));
        } else if (!p.enabled) {
          const enable = button('Aktifkan', 'plus', () => guarded(async () => {
            enable.disabled = true;
            try {
              await api('/providers/' + idPath(p.id), { method: 'PUT', body: { enabled: true } });
              await refresh();
              notify(p.name + ' aktif.');
            } finally {
              enable.disabled = false;
            }
          }), 'small');
          controls.append(enable);
        }
        if (!p.managed && p.enabled) controls.append(button('Buka Chat', 'chat', () => useCloudModel(p.id, p.models[0] || ''), 'small'));
        controls.append(test);
        if (!p.managed) controls.append(button('Edit', 'edit', () => editor(p), 'small'));
        if (!p.builtin && !p.managed)
          controls.append(
            button(
              'Hapus provider',
              'trash',
              () =>
                guarded(async () => {
                  if (!confirm('Hapus provider ' + p.name + '?')) return;
                  await api('/providers/' + idPath(p.id), { method: 'DELETE' });
                  await refresh();
                }),
              'icon-only quiet small'
            )
          );
        return el(
          'article',
          { class: 'panel provider-card' },
          el(
            'div',
            { class: 'provider-heading' },
            el('span', { class: 'provider-mark', 'aria-hidden': 'true' },
              p.id === 'huggingface' ? 'HF' : icon('server', 20)),
            el('h2', {}, p.name),
            el(
              'span',
              { class: 'provider-state', 'data-active': String(p.enabled) },
              p.enabled ? 'Aktif' : 'Nonaktif'
            )
          ),
          el('code', { class: 'url-line' }, p.base_url),
          el(
            'dl',
            { class: 'facts' },
            el('dt', {}, p.managed ? 'Model deployment' : 'Model manual'),
            el('dd', {}, p.models.length),
            el('dt', {}, p.managed ? 'Autentikasi' : 'API key'),
            el('dd', {}, p.managed ? 'Google Cloud IAM' : p.has_key ? p.key_hint || 'Tersedia' : 'Belum diisi')
          ),
          controls,
          info
        );
      })
    );
    if (!rows.length) cards.append(empty('Belum ada provider.'));
  }
  paint();
  view.replaceChildren(
    heading(
      'Provider',
      'Kelola koneksi ke server model yang kompatibel dengan OpenAI.',
      el('a', { class: 'btn primary', href: '#server' }, icon('server', 17), 'Deploy model ke GCP'),
      button('Tambah provider', 'plus', () => editor())
    ),
    cards
  );
}
function dailyChart(daily) {
  if (!daily.length) return empty('Belum ada data harian.');
  const width = 720,
    height = 184,
    x0 = 44,
    x1 = 702,
    y0 = 14,
    y1 = 153;
  const ceiling = Math.max(1, ...daily.map((d) => d.runs)),
    slot = (x1 - x0) / daily.length;
  const svgNode = (tag, attrs, content) => {
    const n = document.createElementNS('http://www.w3.org/2000/svg', tag);
    for (const [k, v] of Object.entries(attrs)) n.setAttribute(k, v);
    if (content != null) n.textContent = content;
    return n;
  };
  const svg = svgNode('svg', {
    viewBox: '0 0 ' + width + ' ' + height,
    class: 'chart',
    role: 'img',
    'aria-label': 'Jumlah run harian dari ' + daily[0].date + ' hingga ' + daily.at(-1).date
  });
  const ticks = [...new Set([0, Math.ceil(ceiling / 2), ceiling])];
  for (const n of ticks) {
    const y = y1 - ((y1 - y0) * n) / ceiling;
    svg.append(
      svgNode('line', { x1: x0, x2: x1, y1: y, y2: y, class: 'grid-line' }),
      svgNode('text', { x: x0 - 8, y: y + 4, 'text-anchor': 'end' }, num(n, 0))
    );
  }
  daily.forEach((day, i) => {
    const h = ((y1 - y0) * day.runs) / ceiling,
      w = Math.min(slot * 0.65, 45);
    const x = x0 + slot * (i + 0.5);
    const bar = svgNode('rect', {
      x: x - w / 2,
      y: y1 - h,
      width: w,
      height: h,
      rx: Math.min(3, w / 2),
      class: 'chart-bar'
    });
    bar.append(svgNode('title', {}, day.date + ' · ' + day.runs + ' run'));
    svg.append(bar);
    if (
      i === 0 ||
      i === daily.length - 1 ||
      (i % Math.ceil(daily.length / 6) === 0 && i < daily.length - Math.ceil(daily.length / 12))
    ) {
      svg.append(
        svgNode(
          'text',
          { x, y: y1 + 21, 'text-anchor': 'middle' },
          day.date.slice(8) + '/' + day.date.slice(5, 7)
        )
      );
    }
  });
  return el(
    'div',
    { class: 'chart-wrap' },
    svg,
    el(
      'details',
      {},
      el('summary', {}, 'Lihat data harian'),
      table(
        ['Tanggal', 'Run'],
        daily.map((d) => [d.date, num(d.runs, 0)])
      )
    )
  );
}
export async function metricsPage(view, ctx) {
  const days = el(
    'select',
    { 'aria-label': 'Rentang metrik' },
    [7, 14, 30, 90].map((n) => opt(n, n + ' hari'))
  );
  const statsPanel = el('div', { class: 'stack' }),
    log = el('div', {}),
    filter = el('input', {
      type: 'search',
      placeholder: 'ID model',
      'aria-label': 'Filter log per model'
    });
  const limit = el(
    'select',
    { 'aria-label': 'Batas log' },
    [50, 100, 250, 1000].map((n) => opt(n, n + ' baris'))
  );
  let statsVersion = 0,
    logsVersion = 0;
  const metric = (label, value) =>
    el('div', { class: 'metric' }, el('span', {}, label), el('strong', {}, num(value, 0)));
  async function stats() {
    const version = ++statsVersion;
    const result = await api(
      '/stats?days=' + days.value + '&tz_offset_min=' + -new Date().getTimezoneOffset(),
      { signal: ctx.signal }
    );
    if (version !== statsVersion) return;
    const models = result.models,
      sum = (key) => models.reduce((total, m) => total + m[key], 0);
    statsPanel.replaceChildren(
      el(
        'div',
        { class: 'metrics-grid' },
        metric('Total run', sum('runs')),
        metric('Total token', sum('total_tokens')),
        metric('Run gagal', sum('errors')),
        metric('Dihentikan', sum('aborted'))
      ),
      panel('Aktivitas harian', dailyChart(result.daily)),
      panel(
        'Performa per model',
        table(
          [
            'Model',
            'Provider',
            'Run',
            'Gagal',
            'TTFT rata-rata (ms)',
            'P50 (ms)',
            'P95 (ms)',
            'Tok/s',
            'Total token'
          ],
          models.map((m) => [
            m.model,
            m.provider_name,
            num(m.runs),
            num(m.errors),
            num(m.avg_ttft_ms),
            num(m.p50_latency_ms),
            num(m.p95_latency_ms),
            num(m.avg_tokens_per_sec),
            num(m.total_tokens)
          ])
        )
      ),
      panel(
        'Hasil arena',
        table(
          ['Model', 'Provider', 'Menang', 'Pertandingan', 'Kemenangan'],
          result.arena.map((a) => [
            a.model,
            a.provider_id,
            num(a.wins),
            num(a.matches),
            num(a.win_rate) + '%'
          ]),
          'Belum ada suara pada periode ini.'
        )
      )
    );
  }
  async function logs() {
    const version = ++logsVersion;
    const rows = await api(
      '/runs?limit=' + limit.value + '&model=' + encodeURIComponent(filter.value.trim()),
      { signal: ctx.signal }
    );
    if (version !== logsVersion) return;
    log.replaceChildren(
      table(
        ['Waktu', 'Model', 'Mode', 'Status', 'TTFT (ms)', 'Latensi (ms)', 'Tok/s'],
        rows.map((r) => [
          date(r.created_at),
          r.model,
          r.mode,
          el('span', { title: r.error || '' }, r.status),
          num(r.ttft_ms),
          num(r.latency_ms),
          num(r.tokens_per_sec)
        ]),
        'Log run kosong.'
      )
    );
  }
  days.onchange = () => guarded(stats);
  limit.onchange = () => guarded(logs);
  const logFilters = el(
    'form',
    {
      class: 'actions',
      onsubmit: (e) => {
        e.preventDefault();
        guarded(logs);
      }
    },
    filter,
    limit,
    el('button', { type: 'submit', class: 'btn small' }, 'Terapkan')
  );
  view.replaceChildren(
    heading('Metrik', 'Pantau latensi, penggunaan token, dan performa model.', days),
    statsPanel,
    el(
      'section',
      { class: 'panel stack' },
      el(
        'div',
        { class: 'section-head' },
        el('h2', {}, 'Log run'),
        button(
          'Hapus log',
          'trash',
          () =>
            guarded(async () => {
              if (!confirm('Hapus seluruh log run dan metrik yang dihitung darinya?')) return;
              await api('/runs', { method: 'DELETE' });
              await Promise.all([stats(), logs()]);
            }),
          'small danger'
        )
      ),
      logFilters,
      log
    )
  );
  await Promise.all([stats(), logs()]);
}

export async function serverPage(view, ctx) {
  const [system, vm] = await Promise.all([
    api('/system', { signal: ctx.signal }),
    api('/vm', { signal: ctx.signal })
  ]);
  if (ctx.signal.aborted) return;
  const resources = el('div', { class: 'stack' }),
    vmInfo = el('div', { class: 'stack' });
  let current = vm,
    refreshing = false;
  const enabled = el('input', { type: 'checkbox', checked: vm.autostop.enabled });
  const mins = el('input', {
    type: 'number',
    min: 1,
    max: 10080,
    value: vm.autostop.idle_minutes,
    required: true
  });
  const idleState = el('p', { class: 'muted', 'aria-live': 'polite' });
  const keep = button('Tetap hidupkan', 'clock', () =>
    guarded(async () => {
      const s = await api('/vm/keepalive', { method: 'POST', body: {} });
      current = { ...current, autostop: s };
      drawVm(current);
      notify('Waktu idle direset.');
    })
  );
  const stop = button(
    'Matikan VM',
    'power',
    () => {
      const confirmText = el('input', {
        required: true,
        autocomplete: 'off',
        placeholder: 'STOP',
        pattern: 'STOP'
      });
      const submit = el('button', { type: 'submit', class: 'btn danger' }, 'Matikan VM');
      const form = el(
        'form',
        { class: 'stack' },
        el(
          'p',
          {},
          'Dashboard akan ikut berhenti. Gunakan Starter atau konsol GCP untuk menyalakannya kembali.'
        ),
        field('Ketik STOP untuk melanjutkan', confirmText),
        submit
      );
      const modal = dialog('Matikan VM ' + (current.name || '') + '?', form);
      form.onsubmit = (e) => {
        e.preventDefault();
        guarded(async () => {
          submit.disabled = true;
          try {
            const result = await api('/vm/stop', {
              method: 'POST',
              body: { confirm: confirmText.value }
            });
            if (!result.ok) throw new Error(result.error || 'Gagal mematikan VM.');
            modal.close();
            notify(result.message || 'Permintaan stop diterima.');
            drawVm({ ...current, status: 'STOPPING' });
          } finally {
            submit.disabled = false;
          }
        });
      };
    },
    'danger'
  );
  const submit = el('button', { type: 'submit', class: 'btn' }, 'Simpan auto-stop');
  function drawVm(value) {
    current = value;
    ctx.renderVm(value);
    const facts = el('dl', { class: 'facts' });
    const data = [
      ['Instance', value.name],
      ['Proyek', value.project],
      ['Zona', value.zone],
      ['Mesin', value.machine_type],
      ['IP eksternal', value.external_ip],
      ['GPU', (value.gpus || []).join(', ')]
    ];
    for (const [name, val] of data) if (val) facts.append(el('dt', {}, name), el('dd', {}, val));
    const auto = value.autostop;
    idleState.textContent =
      auto.last_error ||
      'Idle ' +
        Math.floor(auto.idle_seconds / 60) +
        ' menit' +
        (auto.enabled && value.power_enabled
          ? ' · Auto-stop dalam ' + Math.ceil(auto.seconds_until_stop / 60) + ' menit'
          : '');
    const available = value.on_gce && value.power_enabled;
    stop.disabled = !available || value.status !== 'RUNNING';
    keep.disabled = !available;
    submit.disabled = !available;
    mins.disabled = !available;
    enabled.disabled = !available;
    const link = httpLink(value.starter_url, 'Buka halaman Starter');
    vmInfo.replaceChildren(
      ...[
        el(
          'div',
          { class: 'section-head' },
          el('h2', {}, value.fake ? 'Compute Engine · Simulasi' : 'Compute Engine'),
          mark(value.cloud_shell ? 'Cloud Shell' : value.on_gce ? value.status : 'Server lokal')
        ),
        value.on_gce ? facts : el('a', { href: '#instances' }, 'Lihat daftar VM Compute Engine'),
        value.on_gce && !value.power_enabled
          ? el('p', { class: 'muted' }, 'Kontrol daya dinonaktifkan di server.')
          : null,
        value.api_error ? el('p', { class: 'inline-error' }, value.api_error) : null,
        group(stop, link)
      ].filter((node) => node != null)
    );
  }
  function drawSystem(s) {
    const item = (label, pct, detail) =>
      el(
        'div',
        { class: 'resource' },
        el(
          'div',
          { class: 'section-head' },
          el('strong', {}, label),
          el('span', {}, num(pct) + '%')
        ),
        el('progress', { max: 100, value: pct || 0, 'aria-label': label }),
        el('small', {}, detail)
      );
    resources.replaceChildren(
      item('CPU', s.cpu_percent, s.cpu_count + ' CPU logis'),
      item('Memori', s.mem_percent, num(s.mem_used_gb) + ' / ' + num(s.mem_total_gb) + ' GB'),
      item('Disk data', s.disk_percent, num(s.disk_used_gb) + ' / ' + num(s.disk_total_gb) + ' GB'),
      el('h3', {}, 'GPU'),
      ...(s.gpus.length
        ? s.gpus.map((g) =>
            item(
              g.name,
              g.util,
              num(g.mem_used_mb) +
                ' / ' +
                num(g.mem_total_mb) +
                ' MB · ' +
                num(g.temp_c) +
                ' °C · ' +
                num(g.power_w) +
                ' W'
            )
          )
        : [empty('GPU tidak terdeteksi.')])
    );
  }
  async function refresh() {
    if (refreshing) return;
    refreshing = true;
    try {
      const [s, v] = await Promise.all([
        api('/system', { signal: ctx.signal }),
        api('/vm', { signal: ctx.signal })
      ]);
      if (!ctx.signal.aborted) {
        drawSystem(s);
        drawVm(v);
      }
    } finally {
      refreshing = false;
    }
  }
  const autoForm = el(
    'form',
    {
      class: 'stack',
      onsubmit: (e) => {
        e.preventDefault();
        guarded(async () => {
          const s = await api('/vm/autostop', {
            method: 'PUT',
            body: { enabled: enabled.checked, idle_minutes: mins.valueAsNumber }
          });
          drawVm({ ...current, autostop: s });
          notify('Auto-stop disimpan.');
        });
      }
    },
    el('label', { class: 'check' }, enabled, 'Matikan VM secara otomatis saat idle'),
    field('Batas idle (menit)', mins),
    idleState,
    group(submit, keep)
  );
  view.replaceChildren(
    heading(
      'Server & VM',
      'Deploy model ke Google Cloud dan pantau server dashboard.',
      el('a', { href: '#specs', class: 'btn' }, icon('gpu'), 'Cek spek minimum'),
      button('Segarkan', 'refresh', () => guarded(refresh))
    ),
    computeModels(ctx),
    cloudModels(ctx),
    el(
      'div',
      { class: 'server-grid' },
      panel('Resource server dashboard', resources),
      el(
        'div',
        { class: 'stack' },
        el('section', { class: 'panel' }, vmInfo),
        panel('Auto-stop', autoForm)
      )
    )
  );
  drawSystem(system);
  drawVm(vm);
  const interval = setInterval(() => guarded(refresh), 15000);
  ctx.signal.addEventListener('abort', () => clearInterval(interval), { once: true });
}
