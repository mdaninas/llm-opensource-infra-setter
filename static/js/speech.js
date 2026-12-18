import { button, el, group, heading, icon, idPath, notify, panel } from './ui.js';

export function insertSpeech(input, value) {
  const text = value.trim();
  if (!text) return;
  const start = input.selectionStart, end = input.selectionEnd;
  const before = /\S$/.test(input.value.slice(0, start)) && !/^[.,!?]/.test(text) ? ' ' : '';
  const after = /^\S/.test(input.value.slice(end)) ? ' ' : '';
  input.setRangeText(before + text + after, start, end, 'end');
  input.dispatchEvent(new Event('input', { bubbles: true }));
}

const errors = {
  'not-allowed': 'Izinkan mikrofon untuk halaman ini. Jika memakai Web Preview, buka di tab sendiri.',
  'service-not-allowed': 'Browser memblokir layanan dikte. Periksa izin suara di browser.',
  'audio-capture': 'Mikrofon tidak tersedia atau sedang dipakai.',
  'no-speech': 'Suara belum terdengar. Coba lagi lebih dekat ke mikrofon.',
  'language-not-supported': 'Browser ini belum mendukung dikte bahasa Indonesia.',
  network: 'Layanan dikte belum terhubung. Periksa koneksi atau coba Google Chrome.'
};

export function dictation(input, signal, changed) {
  const status = el('div', { class: 'voice-status', role: 'status', hidden: true });
  const mic = button('Dikte', 'mic', toggle, 'quiet chat-attach chat-mic');
  const hint = 'Dikte bahasa Indonesia. Browser dapat mengirim suara ke layanan pengenalan suara.';
  mic.title = hint;
  mic.setAttribute('aria-pressed', 'false');
  let session, timer;
  function finish(restore) {
    session = null;
    clearTimeout(timer);
    status.hidden = true;
    status.textContent = '';
    mic.setAttribute('aria-pressed', 'false');
    mic.setAttribute('aria-label', 'Dikte');
    mic.replaceChildren(icon('mic'), 'Dikte');
    mic.title = hint;
    if (!signal.aborted) {
      changed();
      if (restore) input.focus({ preventScroll: true });
    }
  }
  function toggle() {
    if (session) {
      const previous = session;
      status.textContent = 'Menyelesaikan dikte…';
      clearTimeout(timer);
      timer = setTimeout(() => { if (session === previous) { finish(true); previous.abort(); } }, 5000);
      try { previous.stop(); } catch { finish(true); }
      return;
    }
    const Speech = window.SpeechRecognition || window.webkitSpeechRecognition;
    if (!window.isSecureContext) return notify('Buka HTTPS atau localhost untuk menggunakan mikrofon.', true);
    if (!Speech) return notify('Browser ini belum mendukung dikte. Coba Chrome atau Edge.', true);
    try {
      const active = session = new Speech();
      active.lang = 'id-ID';
      active.continuous = true;
      active.interimResults = true;
      let committed = 0;
      active.onresult = event => {
        if (session !== active || signal.aborted) return;
        const preview = [];
        for (let i = committed; i < event.results.length; i++) {
          const result = event.results[i];
          if (result.isFinal) {
            insertSpeech(input, result[0].transcript);
            committed = i + 1;
          } else preview.push(result[0].transcript);
        }
        status.textContent = preview.join(' ') || 'Mendengarkan…';
      };
      active.onerror = event => {
        if (session !== active) return;
        finish(false);
        if (event.error !== 'aborted') notify(errors[event.error] || 'Dikte gagal. Coba lagi.', true);
      };
      active.onend = () => { if (session === active) finish(true); };
      status.hidden = false;
      status.textContent = 'Mendengarkan… Tekan Stop untuk mengakhiri dikte.';
      mic.setAttribute('aria-pressed', 'true');
      mic.setAttribute('aria-label', 'Hentikan dikte');
      mic.title = 'Hentikan dikte';
      mic.replaceChildren(icon('stop'), 'Stop');
      changed();
      active.start();
    } catch {
      finish(false);
      notify('Dikte tidak bisa dimulai. Cek izin mikrofon.', true);
    }
  }
  signal.addEventListener('abort', () => {
    const active = session;
    finish(false);
    active?.abort();
  }, { once: true });
  return { button: mic, status, active: () => !!session };
}

// Convert browser-specific MediaRecorder formats to mono PCM for Whisper.
export function wav(samples) {
  const buffer = new ArrayBuffer(44 + samples.length * 2);
  const view = new DataView(buffer);
  const write = (n, s) => Array.from(s).forEach((c,i) => view.setUint8(n+i, c.charCodeAt(0)));
  write(0, 'RIFF'); write(8, 'WAVEfmt '); write(36, 'data');
  for (const [offset, value] of [[4, buffer.byteLength-8],[16,16],[24,16000],[28,32000],[40,buffer.byteLength-44]])
    view.setUint32(offset, value, true);
  for (const [offset, value] of [[20,1],[22,1],[32,2],[34,16]]) view.setUint16(offset, value, true);
  for (let i=0; i<samples.length; i++) view.setInt16(44+i*2, Math.max(-32768,Math.min(32767,samples[i]*32768)),true);
  return buffer;
}

export function transcriptionPage(view, vm, signal) {
  const output = el('textarea', { rows: 10, placeholder: 'Transkrip akan muncul di sini…', 'aria-label': 'Transkrip' });
  const info = el('p', { role: 'status', class: 'muted' }, 'Rekam hingga 2 menit. Audio dikirim ke VM ini saat rekaman dihentikan.');
  let recorder, timer;
  const stopTracks = stream => stream?.getTracks().forEach(t => t.stop());
  function reset() {
    clearTimeout(timer);
    stopTracks(recorder?.stream);
    recorder = null;
    record.disabled = false;
    record.replaceChildren(icon('mic'), 'Mulai rekam');
    record.setAttribute('aria-label', 'Mulai rekam');
  }
  async function toggle() {
    if (recorder) {
      record.disabled = true;
      clearTimeout(timer);
      if (recorder.state !== 'inactive') recorder.stop();
      return;
    }
    record.disabled = true;
    let stream;
    try {
      stream = await navigator.mediaDevices.getUserMedia({ audio: true });
      if (signal.aborted) return stopTracks(stream);
      const chunks = [];
      const capture = recorder = new MediaRecorder(stream);
      capture.ondataavailable = e => { if (e.data.size) chunks.push(e.data); };
      capture.onstop = async () => {
        clearTimeout(timer);
        stopTracks(stream);
        if (signal.aborted || recorder !== capture) return;
        record.disabled = true;
        info.textContent = 'Mentranskripsikan suara…';
        try {
          const ctx = new OfflineAudioContext(1,1,16000);
          const decoded = await ctx.decodeAudioData(await new Blob(chunks).arrayBuffer());
          const mix = new OfflineAudioContext(1,decoded.length,16000);
          const node = mix.createBufferSource();
          node.buffer = decoded;
          node.connect(mix.destination);
          node.start();
          const audio = await mix.startRendering();
          const res = await fetch('/api/cloud/vms/' + idPath(vm.id) + '/transcribe', {
            method: 'POST', signal, headers: { 'Content-Type':'audio/wav' }, body: wav(audio.getChannelData(0))
          });
          const body = await res.json();
          if (!res.ok) throw new Error(body.error);
          insertSpeech(output, body.text);
          info.textContent = 'Transkripsi selesai.';
        } catch (e) {
          if (!signal.aborted) info.textContent = e.message || 'Transkripsi gagal.';
        } finally { reset(); }
      };
      capture.onerror = () => { reset(); info.textContent = 'Gagal merekam suara.'; };
      capture.start();
      info.textContent = 'Merekam suara…';
      record.disabled = false;
      record.replaceChildren(icon('stop'), 'Hentikan & transkripsikan');
      record.setAttribute('aria-label', 'Hentikan & transkripsikan');
      timer = setTimeout(toggle, 120000);
    } catch {
      stopTracks(stream);
      reset();
      info.textContent = errors['not-allowed'];
    }
  }
  const record = button('Mulai rekam', 'mic', toggle, 'primary');
  signal.addEventListener('abort', () => {
    if (recorder?.state === 'recording') recorder.stop();
    reset();
  }, { once: true });
  view.replaceChildren(heading(vm.name, vm.model, el('a', {class:'btn',href:'#instances'}, 'Daftar VM')),
    panel('Transkripsi suara', info, output, group(record, button('Salin teks', 'copy', async () => {
      try { await navigator.clipboard.writeText(output.value); notify('Transkrip disalin.'); }
      catch { output.select(); notify('Tekan Ctrl+C untuk menyalin.'); }
    }))));
}
