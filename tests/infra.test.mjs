import { test } from 'node:test';
import assert from 'node:assert/strict';
import { vmPlan } from '../static/js/pages/compute.js';
import { example, estimate, loadModel, modelId, profileFromHub } from '../static/js/infra.js';

const base = { ...example, bits: 16, tokens: 8192, parallel: 1, capacity: 24, reserve: 15 };
test('Compute Engine estimates include disk and IP and enforce minimum resources', () => {
  const model = { params: 7.62, min: 4 }, region = { id: 'asia-southeast2', rate: 0.0901 };
  const plan = vmPlan(model, region, 4, 30);
  assert.ok(plan.fits && plan.hourly > 2 * region.rate + 0.005 && plan.diskMonth > 0);
  assert.equal(vmPlan(model, region, 2, 30).fits, false);
  assert.equal(vmPlan(model, region, 4, 20).fits, false);
  assert.ok(vmPlan(model, region, 8, 60).hourly > plan.hourly);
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
