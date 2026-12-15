import {
  api,
  el,
  group,
  button,
  field,
  heading,
  icon,
  guarded,
  notify,
  store,
  empty
} from '../ui.js';
import { modelPicker, formatted, stream, applyEvent } from '../models.js';

export async function arenaPage(view, ctx) {
  const providers = await ctx.fetchProviders();
  if (ctx.signal.aborted) return;
  let pickers = [],
    round = null,
    busy = false;
  const selectors = el('div', { class: 'arena-selectors' }),
    results = el('div', { class: 'arena-results' });
  const prompt = el('textarea', {
    rows: 3,
    required: true,
    placeholder: 'Tulis satu prompt untuk semua model…'
  });
  const feedback = el('div', { 'aria-live': 'polite', class: 'muted' });
  const run = button('Bandingkan model', 'play', () => guarded(compare), 'primary');
  const add = button('Tambah model', 'plus', () => addPicker());
  const chosen = store.get('model', {});
  function paint() {
    selectors.replaceChildren(
      ...pickers.map((p, i) =>
        el(
          'div',
          { class: 'target-card' },
          el(
            'div',
            { class: 'section-head' },
            el('h3', {}, 'Model ' + String.fromCharCode(65 + i)),
            pickers.length > 2 && !busy
              ? button(
                  'Hapus model',
                  'close',
                  () => {
                    pickers.splice(i, 1);
                    paint();
                  },
                  'icon-only quiet small'
                )
              : null
          ),
          p.view
        )
      )
    );
    for (const p of pickers) {
      p.provider.disabled = busy;
      p.input.disabled = busy || !p.provider.value;
    }
    add.disabled = busy || pickers.length >= 4;
    run.disabled = busy;
    prompt.disabled = busy;
  }
  function addPicker(selected) {
    if (pickers.length >= 4) return;
    pickers.push(modelPicker(providers, selected, ctx.signal));
    paint();
  }
  addPicker(chosen);
  const alternative = providers
    .filter((p) => p.enabled)
    .find((p) => p.id !== pickers[0].provider.value);
  const first = providers.find((p) => p.id === pickers[0].provider.value);
  addPicker(
    alternative
      ? { provider_id: alternative.id }
      : { provider_id: first?.id, model: first?.models[1] }
  );
  async function vote(index) {
    if (!round || round.voted || busy) return;
    const current = round;
    current.voted = true;
    paintWinner(current);
    try {
      await api('/arena/vote', {
        method: 'POST',
        body: { prompt: current.prompt, contenders: current.targets, winner: index }
      });
      current.winner = index;
      notify('Suara disimpan.');
    } catch (err) {
      current.voted = false;
      throw err;
    } finally {
      paintWinner(current);
    }
  }
  function paintWinner(current) {
    if (round !== current) return;
    current.votes.replaceChildren();
    if (current.winner != null)
      current.votes.append(
        el(
          'strong',
          {},
          current.winner === 'tie'
            ? 'Hasil seri'
            : 'Pemenang · Model ' + String.fromCharCode(65 + current.winner)
        )
      );
    else if (current.messages.every((m) => !m.error))
      current.votes.append(
        el('h3', {}, 'Respons mana yang terbaik?'),
        group(
          ...current.targets.map((t, i) => {
            const b = button('Model ' + String.fromCharCode(65 + i), 'check', () =>
              guarded(() => vote(i))
            );
            b.disabled = current.voted;
            return b;
          }),
          Object.assign(
            button('Seri', null, () => guarded(() => vote('tie'))),
            { disabled: current.voted }
          )
        )
      );
  }
  async function compare() {
    if (busy) return;
    const text = prompt.value.trim();
    if (!text) {
      prompt.focus();
      return;
    }
    const targets = pickers.map((p) => p.value());
    if (new Set(targets.map((t) => JSON.stringify(t))).size !== targets.length)
      throw new Error('Pilih kombinasi provider dan model yang berbeda.');
    const current = {
      prompt: text,
      targets,
      votes: el('div', { class: 'vote-bar' }),
      messages: targets.map((t) => ({
        role: 'assistant',
        content: '',
        reasoning: '',
        model: t.model
      }))
    };
    round = current;
    busy = true;
    paint();
    const cards = targets.map((t, i) =>
      el(
        'article',
        { class: 'panel arena-answer' },
        el(
          'div',
          { class: 'message-title' },
          el('span', { class: 'avatar' }, String.fromCharCode(65 + i)),
          el('strong', {}, t.model)
        ),
        formatted(current.messages[i])
      )
    );
    results.replaceChildren(el('div', { class: 'arena-grid' }, cards), current.votes);
    const ctrl = new AbortController(),
      stop = () => ctrl.abort();
    ctx.signal.addEventListener('abort', stop, { once: true });
    feedback.replaceChildren(button('Hentikan perbandingan', 'stop', stop, 'small'));
    try {
      await Promise.all(
        targets.map(async (target, i) => {
          const m = current.messages[i];
          let raf;
          const draw = () => {
            raf = 0;
            cards[i].querySelector('.response')?.replaceWith(formatted(m));
          };
          try {
            await stream(
              { ...target, messages: [{ role: 'user', content: text }], params: {}, mode: 'arena' },
              ctrl.signal,
              (e) => {
                applyEvent(m, e);
                if (!raf) raf = requestAnimationFrame(draw);
              }
            );
          } catch (err) {
            m.error = err.name === 'AbortError' ? 'Respons dihentikan.' : err.message;
          } finally {
            cancelAnimationFrame(raf);
            draw();
          }
        })
      );
    } finally {
      ctx.signal.removeEventListener('abort', stop);
      busy = false;
      paint();
      feedback.replaceChildren();
      paintWinner(current);
    }
  }
  view.replaceChildren(
    heading('Arena', 'Bandingkan respons dua hingga empat model untuk prompt yang sama.'),
    el(
      'section',
      { class: 'panel stack' },
      el('div', { class: 'section-head' }, el('h2', {}, 'Peserta arena'), add),
      selectors,
      field('Prompt perbandingan', prompt),
      group(run, feedback)
    ),
    results
  );
}
