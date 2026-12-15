// All capacities below are GiB. Hub parameter counts include inactive MoE experts.
const GiB = 1024 ** 3;
const positive = n => Number.isFinite(n) && n > 0;
const integer = n => positive(n) && Number.isSafeInteger(n);

export function modelId(value) {
  const id = value.trim().replace(/^https:\/\/huggingface\.co\//i, '').replace(/\/$/, '');
  const parts = id.split('/');
  if (parts.length !== 2 || parts.some(s => !/^[\w-][\w.-]{0,95}$/.test(s)
    || s.endsWith('.') || s.endsWith('-') || s.startsWith('-') || /--|\.\./.test(s)))
    throw new Error('Masukkan ID pemilik/model atau URL halaman model di huggingface.co.');
  return id;
}

// Decoder attention only. K and V each use two bytes, independent of weight precision.
function cacheProfile(cfg) {
  const layers = cfg.num_hidden_layers ?? cfg.n_layer;
  const heads = cfg.num_attention_heads ?? cfg.n_head;
  const kv = cfg.num_key_value_heads ?? heads;
  const dim = cfg.head_dim ?? (cfg.hidden_size ?? cfg.n_embd) / heads;
  const types = cfg.layer_types;
  if (![layers, kv, dim].every(integer) || cfg.kv_lora_rank || cfg.is_encoder_decoder ||
      (types && (!Array.isArray(types) || types.length !== layers ||
       types.some(t => !['full_attention', 'sliding_attention'].includes(t))))) return null;
  const window = integer(cfg.sliding_window) && cfg.use_sliding_window !== false ? cfg.sliding_window : 0;
  const local = window ? (types ? types.filter(t => t === 'sliding_attention').length : layers) : 0;
  const globalKv = cfg.num_global_key_value_heads ?? kv;
  const globalDim = cfg.global_head_dim ?? dim;
  if (![globalKv, globalDim].every(integer)) return null;
  return {
    full: (layers - local) * globalKv * globalDim * 4,
    sliding: local * kv * dim * 4,
    window
  };
}

export function profileFromHub(id, info, config) {
  const cfg = config?.text_config ?? config ?? {};
  const tensors = info?.safetensors;
  const packed = !!(config?.quantization_config || cfg.quantization_config ||
    Object.keys(tensors?.parameters ?? {}).some(type => /^[IU](8|16|32)$/.test(type)));
  // Packed tensor element counts can be much smaller than the original parameter count.
  const total = info?.gguf?.total ?? (packed ? null : tensors?.total);
  const cache = cacheProfile(cfg);
  const limit = cfg.max_position_embeddings ?? cfg.n_positions ?? info?.gguf?.context_length;
  return {
    id, params: integer(total) ? total / 1e9 : null, cache, packed,
    limit: integer(limit) ? limit : null,
    moe: !!(cfg.num_experts || cfg.num_local_experts || cfg.enable_moe_block || cfg.n_routed_experts)
  };
}

export async function loadModel(value, signal) {
  const id = modelId(value);
  const controller = new AbortController();
  const abort = () => controller.abort();
  signal?.addEventListener('abort', abort, { once: true });
  const timer = setTimeout(abort, 12000);
  async function read(path) {
    const res = await fetch('https://huggingface.co/' + path, {
      credentials: 'omit', referrerPolicy: 'no-referrer', signal: controller.signal
    });
    if (!res.ok) return null;
    return res.json();
  }
  try {
    const [info, config] = await Promise.allSettled([
      read('api/models/' + id + '?expand=safetensors&expand=gguf'),
      read(id + '/raw/main/config.json')
    ]);
    if (!info.value && !config.value)
      throw new Error('Metadata tidak tersedia. Periksa ID, akses publik, dan koneksi, atau pilih Input manual.');
    return profileFromHub(id, info.value, config.value);
  } finally {
    clearTimeout(timer);
    signal?.removeEventListener('abort', abort);
  }
}

// Planning assumptions, not a claim that a quantized checkpoint exists.
export const precisions = [
  { bits: 16, label: 'FP16 / BF16', bytes: 2 },
  { bits: 8, label: '8 bit', bytes: 1.1 },
  { bits: 4, label: '4 bit', bytes: 0.6 },
  { bits: 32, label: 'FP32', bytes: 4 }
];

export function estimate({ params, bits, tokens, parallel, cache, kvKiB, limit, reserve, capacity }) {
  const format = precisions.find(p => p.bits === bits);
  if (!format || !positive(params) || params > 10000 || !integer(tokens) || tokens > 10000000 ||
      !integer(parallel) || parallel > 1024 || !positive(capacity) || capacity > 100000 ||
      !Number.isFinite(reserve) || reserve < 0 || reserve > 100)
    throw new Error('Periksa jumlah parameter, konteks, sesi, kapasitas, dan cadangan.');
  if (limit && tokens > limit) throw new Error('Konteks melebihi batas model (' + limit + ' token).');
  if (!cache && (!positive(kvKiB) || kvKiB > 1000000))
    throw new Error('Isi ukuran cache KV per token atau gunakan konfigurasi model.');
  const weights = params * 1e9 * format.bytes / GiB;
  const cacheBytes = cache
    ? cache.full * tokens + cache.sliding * Math.min(tokens, cache.window)
    : kvKiB * 1024 * tokens;
  const kv = cacheBytes * parallel / GiB;
  const runtime = Math.max(1, (weights + kv) * reserve / 100);
  const required = weights + kv + runtime;
  return { weights, kv, runtime, required, fits: required <= capacity,
    disk: Math.ceil(weights + 20), cpuRam: Math.ceil(required + 2) };
}

// Offline demo snapshot. The live lookup and manual mode use the same estimator.
export const example = profileFromHub('google/gemma-4-26B-A4B-it',
  { safetensors: { total: 25805936206 } },
  { text_config: {
    num_hidden_layers: 30, num_key_value_heads: 8, head_dim: 256,
    num_global_key_value_heads: 2, global_head_dim: 512, sliding_window: 1024,
    layer_types: Array.from({ length: 30 }, (_, i) => (i + 1) % 6 ? 'sliding_attention' : 'full_attention'),
    max_position_embeddings: 262144, enable_moe_block: true
  } });
