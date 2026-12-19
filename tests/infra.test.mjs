import { test } from 'node:test';
import assert from 'node:assert/strict';
import { insertSpeech, wav } from '../static/js/speech.js';
import { allowsChatImages, chatContent } from '../static/js/pages/chat.js';
import { recommend, vmCost, readyToDeploy, needsCpuAlternative, modelRuntime } from '../static/js/pages/compute.js';
import { canRequestBoth, quotaReason, quotaWarning, requestTarget, syncRequest } from '../static/js/pages/gpu-quota.js';
import { example, estimate, loadModel, modelId, profileFromHub } from '../static/js/infra.js';

const base = { ...example, bits: 16, tokens: 8192, parallel: 1, capacity: 24, reserve: 15 };
test('dictation replaces the selected text, preserves the rest and triggers draft saving', () => {
  const events = [];
  const input = {
    value: 'ini[pilih]saya', selectionStart: 3, selectionEnd: 10,
    setRangeText(text, start, end) { this.value = this.value.slice(0, start) + text + this.value.slice(end); },
    dispatchEvent(event) { events.push(event.type); }
  };
  insertSpeech(input, ' pesan ');
  insertSpeech(input, ' ');
  assert.equal(input.value, 'ini pesan saya');
  assert.deepEqual(events, ['input']);
});
test('Whisper recording uses mono 16 kHz PCM with bounded samples', () => {
  const buffer = wav([-2, 0.5, 2]);
  const data = new DataView(buffer);
  assert.equal(Buffer.from(buffer, 0, 4).toString(), 'RIFF');
  assert.equal(data.getUint16(22, true), 1);
  assert.equal(data.getUint32(24, true), 16000);
  assert.equal(data.getUint32(40, true), 6);
  assert.deepEqual([44,46,48].map(offset => data.getInt16(offset, true)), [-32768,16384,32767]);
});
test('recommend a compatible GPU for larger models with regional and CPU overrides', () => {
  const cpu = { gpu: '', zones: ['asia-southeast2-a'], rate: 0.09 };
  const t4 = { gpu: 'T4', zones: ['asia-southeast2-b'], rate: 0.6 };
  const l4 = { gpu: 'L4', zones: ['asia-southeast1-b'], rate: 0.87 };
  const plan = { format: 'GGUF', weights: 4, options: [cpu,t4,l4] };
  assert.equal(recommend(plan), t4);
  assert.equal(recommend(plan, 'gpu', 'asia-southeast1'), l4);
  assert.equal(recommend(plan, 'cpu'), cpu);
  assert.equal(recommend({ ...plan, weights: 1 }), cpu);
  assert.equal(recommend({ ...plan, format:'Safetensors', weights:1, options:[l4] }), l4);
  const price = vmCost(t4, 60);
  assert.equal(price.hourly, t4.rate + 0.005 + price.diskMonth / 730);
  assert.ok(vmCost(t4, 80).hourly > price.hourly);
});
test('automatic CPU alternatives require verified zero remaining quota on a GPU', () => {
  const gpu = { gpu: 'NVIDIA L4' };
  const zero = { quota: { remaining: 0 } };
  assert.ok(needsCpuAlternative(gpu, { ...zero, price_error: 'Cloud Billing disabled' }));
  for (const check of [null, {}, { quota: { remaining: null } }, { quota: { remaining: 1 } },
    { ...zero, quota_error: '403' }]) assert.equal(needsCpuAlternative(gpu, check), false);
  assert.equal(needsCpuAlternative({ gpu: '' }, zero), false);
});
test('GGUF CPU plans scale cores with weight size and retain compatible regional choices', () => {
  const options = ['asia-southeast2', 'asia-southeast1'].flatMap(region =>
    [2,4,8,16].map(cpu => ({ gpu:'', cpu, ram:4*cpu, zones:[region + '-a'] })));
  const region = 'asia-southeast1';
  for (const [weights, cores] of [[1,2], [2,4], [4.64,8], [12,16]]) {
    const pick = recommend({format:'GGUF', weights, options}, 'cpu', region);
    assert.equal(pick.cpu, cores);
    assert.deepEqual(pick.zones, [region + '-a']);
  }
  assert.equal(recommend({format:'GGUF', weights:4, options}, 'cpu', 'other'), undefined);
});
test('GGUF vision uses llama.cpp and only image-capable VM tasks accept attachments', () => {
  const vision = { format: 'GGUF', task: 'vision', projector: 'mmproj-F16.gguf' };
  assert.equal(modelRuntime(vision), 'llama.cpp');
  assert.equal(modelRuntime({ format: 'GGUF', task: 'chat' }), 'Ollama');
  assert.equal(modelRuntime({ format: 'Safetensors', task: 'vision' }), 'vLLM');
  assert.ok(allowsChatImages(vision));
  assert.ok(allowsChatImages({ task: 'image-classification' }));
  assert.ok(allowsChatImages(null)); // External providers use their own model picker.
  for (const task of ['chat', 'embedding', 'seq2seq', 'classification', 'speech', undefined])
    assert.equal(allowsChatImages({ task }), false);
});
test('chat sends pasted images as inline OpenAI image parts with or without a prompt', () => {
  const image = { name: 'screenshot.png', data: 'data:image/png;base64,iVBORw0KGgo=' };
  const part = { type: 'image_url', image_url: { url: image.data } };
  assert.deepEqual(chatContent('Baca teksnya', [image]), [{ type: 'text', text: 'Baca teksnya' }, part]);
  assert.deepEqual(chatContent('', [image]), [part]);
  assert.equal(chatContent('Halo', []), 'Halo');
});
test('cloud prices replace every local rate and GPU checks fail closed', () => {
  const machine = { gpu: 'NVIDIA L4', rate: 99 };
  const rates = { compute: 0.2, gpu: 0.7, disk: 0.13, ipv4: 0.004 };
  const price = vmCost(machine, 100, rates);
  assert.equal(price.diskMonth, 13);
  assert.equal(price.hourly, 0.2 + 0.7 + 0.004 + 13 / 730);
  assert.equal(readyToDeploy(machine), false);
  assert.equal(readyToDeploy(machine, { rates }), false);
  assert.equal(readyToDeploy(machine, { rates, quota: { remaining: 0 } }), false);
  assert.equal(readyToDeploy(machine, { quota: { remaining: 1 } }), false);
  assert.equal(readyToDeploy(machine, { rates, quota: { remaining: 1 } }), true);
  assert.equal(readyToDeploy(machine, { rates, quota: { remaining: 1 } }, {allowed:false}), false);
  assert.equal(readyToDeploy(machine, { rates, quota: { remaining: 1 } }, {allowed:true}), true);
  assert.equal(readyToDeploy({ gpu: '' }, { rates }, {allowed:false}), false);
  assert.equal(readyToDeploy({ gpu: '' }, { rates }), true);
});
test('GPU warnings identify zero limits, existing usage, and both scopes', () => {
  const zero = { limit: 0, usage: 0, remaining: 0 };
  const full = { limit: 2, usage: 2, remaining: 0 };
  const free = { limit: 2, usage: 1, remaining: 1 };
  assert.match(quotaWarning({ global: zero, regional: zero }), /global dan regional masih nol/);
  assert.match(quotaWarning({ global: free, regional: full }), /regional belum cukup/);
  assert.match(quotaWarning({ global: zero, regional: free }), /global masih nol/);
  assert.equal(quotaWarning({ global: free, regional: free }), '');
});
test('request targets are absolute, bounded, and suppressed during review or quota propagation', () => {
  const empty = { limit: 0, usage: 0, remaining: 0, request: null, blocked: null };
  assert.equal(requestTarget(empty), 1);
  assert.equal(requestTarget({ ...empty, limit: 3, usage: 3 }), 4);
  assert.equal(requestTarget({ ...empty, limit: 2147483647 }), null);
  assert.equal(requestTarget({ ...empty, blocked: 'Akses belum tersedia.' }), null);
  for (const status of ['partial', 'denied', 'closed']) {
    assert.equal(requestTarget({ ...empty, request: { status, granted: 0 } }), 1);
  }
  for (const request of [{ status: 'pending', requested: 1 }, { status: 'approved', granted: 1 },
    { status: 'approved', granted: -1 }]) {
    assert.equal(requestTarget({ ...empty, request }), null);
    assert.equal(readyToDeploy({ gpu: 'NVIDIA L4' }, { rates: {}, quota: { ...empty, request } }), false);
  }
});
test('combined GPU increases require two missing and adjustable limits', () => {
  const full = { limit: 3, usage: 3, remaining: 0 };
  const zero = { limit: 0, usage: 0, remaining: 0 };
  assert.ok(canRequestBoth({ global: full, regional: zero }));
  for (const item of [{ remaining: 1 }, { blocked: 'Not eligible' },
    { request: { status: 'pending' } }, { request: { granted: 1 } }]) {
    assert.equal(canRequestBoth({ global: { ...zero, ...item }, regional: full }), false);
    assert.equal(canRequestBoth({ global: full, regional: { ...zero, ...item } }), false);
  }
});
test('GPU justification follows the model, task and separate target limits without credentials', () => {
  const vm = { model: 'google/gemma-4-E4B-it', task: 'Chat multimodal', vram: 20, machine: 'g2-standard-8',
    gpu: 'NVIDIA L4', region: 'asia-southeast1', account: 'private@example.org', source: 'private-url' };
  const text = quotaReason(vm, { global: 4, regional: 1 });
  for (const phrase of [vm.model, vm.machine, vm.gpu, vm.region, '20 GiB', 'chat multimodal', 'global menjadi 4',
    'asia-southeast1 menjadi 1']) assert.ok(text.includes(phrase), phrase);
  assert.doesNotMatch(text, /private|undefined/);
  const speech = quotaReason({ ...vm, model: 'openai/whisper-small', task: 'Transkripsi suara' }, { regional: 2 });
  assert.match(speech, /openai\/whisper-small untuk transkripsi suara/);
  assert.doesNotMatch(speech, /global|gemma/i);
});
test('GPU status refresh preserves a new submission until the list catches up', () => {
  const pending = { status: 'pending', updated_at: '2026-04-20T15:30:00Z' };
  const old = { status: 'denied', updated_at: '2026-04-19T07:20:00Z' };
  const approved = { status: 'approved', updated_at: '2026-04-21T07:20:00Z' };
  assert.equal(syncRequest(null, pending), pending);
  assert.equal(syncRequest(old, pending), pending);
  assert.equal(syncRequest(approved, pending), approved);
  assert.equal(syncRequest(approved), approved);
});
test('accepts model IDs and page links, rejects other destinations', () => {
  assert.equal(modelId('https://huggingface.co/' + example.id + '/'), example.id);
  assert.equal(modelId('Qwen/Qwen2.5-0.5B-Instruct'), 'Qwen/Qwen2.5-0.5B-Instruct');
  for (const value of ['a/..', 'foo', 'https://evil.test/x', 'foo/bar?token=x', 'a/b/c'])
    assert.throws(() => modelId(value));
});
test('MoE counts all resident weights and limits only local attention', () => {
  const result = estimate(base);
  assert.equal(result.weights, 25805936206 * 2 / 1024 ** 3);
  assert.equal(result.kv, (5 * 2 * 512 * 8192 + 25 * 8 * 256 * 1024) * 4 / 1024 ** 3);
  assert.equal(result.fits, false);
  assert.equal(estimate({ ...base, bits: 4 }).fits, true);
  const parallel = estimate({ ...base, parallel: 4 });
  assert.equal(parallel.kv, result.kv * 4);
  assert.equal(parallel.weights, result.weights);
  assert.throws(() => estimate({ ...base, tokens: 262145 }));
});
test('dense grouped-query model infers head dimension and supports CPU planning', () => {
  const model = profileFromHub('a/b', { safetensors: { total: 494032768 } },
    { num_hidden_layers: 24, num_attention_heads: 14, num_key_value_heads: 2, hidden_size: 896,
      use_sliding_window: false, sliding_window: 1024 });
  const result = estimate({ ...base, ...model, tokens: 2048 });
  assert.equal(result.kv, 24 * 2 * 64 * 4 * 2048 / 1024 ** 3);
  assert.equal(result.runtime, 1);
  assert.equal(result.cpuRam, 4);
});
test('manual KV and invalid input', () => {
  const opts = { ...base, cache: null, kvKiB: 128 };
  assert.equal(estimate(opts).kv, 1);
  assert.equal(estimate({ ...opts, capacity: estimate(opts).required }).fits, true);
  for (const change of [{ bits: 5 }, { parallel: 1.5 }, { params: NaN }, { capacity: 0 },
    { kvKiB: undefined }, { reserve: -1 }, { tokens: 0 }])
    assert.throws(() => estimate({ ...opts, ...change }));
});
test('incomplete and packed metadata requires explicit input', () => {
  const packed = profileFromHub('x/y', { safetensors: { total: 123, parameters: { I32: 4 } } });
  assert.equal(packed.params, null);
  assert.equal(packed.cache, null);
  const gguf = profileFromHub('x/y', { gguf: { total: 7000000000, context_length: 4096 } });
  assert.equal(gguf.params, 7);
  assert.equal(gguf.limit, 4096);
});
test('lookup fetches public metadata only and tolerates a gated config', async t => {
  const fetch = t.mock.method(globalThis, 'fetch', async (url, opts) => {
    assert.equal(opts.credentials, 'omit');
    assert.equal(opts.referrerPolicy, 'no-referrer');
    if (url === 'https://huggingface.co/owner/model/raw/main/config.json') return { ok: false };
    assert.equal(url, 'https://huggingface.co/api/models/owner/model?expand=safetensors&expand=gguf');
    return { ok: true, json: () => ({ safetensors: { total: 1000000000 } }) };
  });
  const model = await loadModel('owner/model');
  assert.equal(fetch.mock.callCount(), 2);
  assert.equal(model.params, 1);
  assert.equal(model.cache, null);
  fetch.mock.mockImplementation(async () => ({ ok: false }));
  await assert.rejects(loadModel('owner/absent'), /Metadata/);
});
