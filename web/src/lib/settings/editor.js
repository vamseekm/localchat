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

// A return to Settings must wait for writes from the previous visit.
let pending = Promise.resolve();
/** @template T
 * @param {() => Promise<T>} operation */
export function ordered(operation) {
  const result = pending.then(operation);
  pending = result.then(() => {}, () => {});
  return result;
}
