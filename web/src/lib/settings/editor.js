export const PROMPT_PRESET_NAME_MAX = 80;

export const defaults = {
  auto_load_last_weights: true,
  idle_unload_minutes: /** @type {number | null} */ (null),
  context_length: 8192,
  max_output_tokens: /** @type {number | null} */ (4096),
  kv_cache_quant: /** @type {'f16' | 'q8_0' | 'q4_0'} */ ('f16'),
  enable_thinking: true,
  enable_web_search: true,
  enable_python: true,
  openai_api_enabled: false,
  openai_api_require_key: false,
  temperature: 0.7,
  top_p: 0.9,
  system_prompt: ''
};

export const idleUnloadOptions = /** @type {const} */ ([
  { label: 'Off', value: null },
  { label: '5m', value: 5 },
  { label: '15m', value: 15 },
  { label: '30m', value: 30 },
  { label: '1h', value: 60 }
]);

export const contextLengthOptions = /** @type {const} */ ([
  { label: '4K', value: 4096 },
  { label: '8K', value: 8192 },
  { label: '16K', value: 16384 },
  { label: '32K', value: 32768 },
  { label: '64K', value: 65536 },
  { label: '128K', value: 131072 }
]);

export const maxOutputOptions = /** @type {const} */ ([
  { label: '512', value: 512 },
  { label: '1K', value: 1024 },
  { label: '2K', value: 2048 },
  { label: '4K', value: 4096 },
  { label: '8K', value: 8192 },
  { label: 'Max', value: null }
]);

export const kvCacheOptions = /** @type {const} */ ([
  { label: 'FP16', value: 'f16' },
  { label: 'Q8_0', value: 'q8_0' },
  { label: 'Q4_0', value: 'q4_0' }
]);

const tokenNumberFormat = new Intl.NumberFormat('en-US');

/** Format an exact integer token count with thousands separators.
 * @param {number} tokens */
export function formatTokens(tokens) {
  return tokenNumberFormat.format(Math.max(0, Math.round(tokens)));
}

/** Mask an API key for read-only display (e.g. `lc-8f3a••••••••c91d`) while keeping full copyable
 * value out of visible DOM text.
 * @param {string | null | undefined} key */
export function maskApiKey(key) {
  const trimmed = key?.trim() ?? '';
  if (!trimmed) return '';
  if (trimmed.length <= 12) return '••••••••';
  return `${trimmed.slice(0, 7)}••••••••${trimmed.slice(-4)}`;
}

/** @param {'temperature' | 'top_p'} field
 * @param {number} value
 * @param {number} direction */
export function step(field, value, direction) {
  const [min, max, increment] = field === 'temperature' ? [0, 200, 10] : [10, 100, 5];
  return Math.min(max, Math.max(min, Math.round(value * 100) + direction * increment)) / 100;
}

/** Sort prompt presets case-insensitively by name, breaking ties by creation time.
 * @template {{ name: string, created_at: number }} T
 * @param {readonly T[]} presets
 * @returns {T[]} */
export function sortPromptPresets(presets) {
  return [...presets].sort((a, b) => {
    const byName = a.name.localeCompare(b.name, undefined, { sensitivity: 'base' });
    return byName !== 0 ? byName : a.created_at - b.created_at;
  });
}

/** Collapse newlines and extra spaces for a single-line collapsed preset preview.
 * @param {string} prompt */
export function promptExcerpt(prompt) {
  return prompt.replace(/\s+/g, ' ').trim();
}

/** Resolve the composer prompt trigger label and active mode for a conversation.
 * @param {{ prompt_preset_id: string | null, system_prompt: string | null }} selection
 * @param {readonly { id: string, name: string }[]} presets
 * @returns {{ mode: 'default' | 'preset' | 'custom', label: string, presetId: string | null, customText: string }} */
export function resolvePromptDisplay(selection, presets) {
  if (selection.prompt_preset_id) {
    const match = presets.find(preset => preset.id === selection.prompt_preset_id);
    if (match) {
      return { mode: 'preset', label: match.name, presetId: match.id, customText: '' };
    }
  }
  const custom = selection.system_prompt?.trim() ?? '';
  if (custom) {
    return { mode: 'custom', label: 'Custom', presetId: null, customText: selection.system_prompt ?? custom };
  }
  return { mode: 'default', label: 'Prompt', presetId: null, customText: '' };
}

/** Build the JSON payload for creating or updating a conversation's prompt selection.
 * @param {{ prompt_preset_id: string | null, system_prompt: string | null }} selection
 * @param {'create' | 'patch'} kind */
export function conversationPromptBody(selection, kind) {
  const presetId = selection.prompt_preset_id?.trim() || null;
  const custom = selection.system_prompt?.trim() || null;
  if (presetId) return { prompt_preset_id: presetId };
  if (custom) return { system_prompt: custom };
  return kind === 'patch' ? { prompt_preset_id: null, system_prompt: null } : {};
}

// A return to Settings must wait for writes from the previous visit.
let pending = Promise.resolve();
/** @template T
 * @param {() => Promise<T>} operation */
export function ordered(operation) {
  const result = pending.then(operation);
  pending = result.then(() => {}, () => {});
  return result;
}
