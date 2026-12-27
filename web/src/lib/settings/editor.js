export const PROMPT_PRESET_NAME_MAX = 80;

export const defaults = {
  auto_load_last_weights: true,
  idle_unload_minutes: /** @type {number | null} */ (null),
  enable_thinking: true,
  enable_web_search: true,
  enable_python: true,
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
