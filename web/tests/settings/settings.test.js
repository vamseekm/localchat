import assert from 'node:assert/strict';
import test from 'node:test';
import {
  PROMPT_PRESET_NAME_MAX,
  conversationPromptBody,
  defaults,
  idleUnloadOptions,
  promptExcerpt,
  resolvePromptDisplay,
  sortPromptPresets,
  step
} from '../../src/lib/settings/editor.js';

test('defaults enable thinking and Python execution and disable idle unload', () => {
  assert.equal(defaults.auto_load_last_weights, true);
  assert.equal(defaults.idle_unload_minutes, null);
  assert.equal(defaults.enable_thinking, true);
  assert.equal(defaults.enable_python, true);
  assert.equal(PROMPT_PRESET_NAME_MAX, 80);
  assert.deepEqual(idleUnloadOptions, [
    { label: 'Off', value: null },
    { label: '5m', value: 5 },
    { label: '15m', value: 15 },
    { label: '30m', value: 30 },
    { label: '1h', value: 60 }
  ]);
});

test('steps round and clamp at the Settings limits', () => {
  assert.equal(step('temperature', 0.7, 1), 0.8);
  assert.equal(step('temperature', 2, 1), 2);
  assert.equal(step('temperature', 0, -1), 0);
  assert.equal(step('top_p', 0.9, 1), 0.95);
  assert.equal(step('top_p', 1, 1), 1);
  assert.equal(step('top_p', 0.1, -1), 0.1);
});

test('prompt preset helpers sort case-insensitively, collapse excerpts, and resolve states', () => {
  const presets = sortPromptPresets([
    { id: 'p2', name: 'writer', prompt: 'Write\n  clearly.', created_at: 2 },
    { id: 'p1', name: 'Code reviewer', prompt: 'Find bugs first.', created_at: 3 },
    { id: 'p3', name: 'Writer', prompt: 'Second', created_at: 1 }
  ]);
  assert.deepEqual(presets.map(p => p.id), ['p1', 'p3', 'p2']);
  assert.equal(promptExcerpt('  Line one\n\n  line   two  '), 'Line one line two');

  assert.deepEqual(
    resolvePromptDisplay({ prompt_preset_id: null, system_prompt: null }, presets),
    { mode: 'default', label: 'Prompt', presetId: null, customText: '' }
  );
  assert.deepEqual(
    resolvePromptDisplay({ prompt_preset_id: 'p1', system_prompt: null }, presets),
    { mode: 'preset', label: 'Code reviewer', presetId: 'p1', customText: '' }
  );
  assert.deepEqual(
    resolvePromptDisplay({ prompt_preset_id: null, system_prompt: 'Speak briefly.' }, presets),
    { mode: 'custom', label: 'Custom', presetId: null, customText: 'Speak briefly.' }
  );
  assert.deepEqual(
    resolvePromptDisplay({ prompt_preset_id: 'deleted', system_prompt: null }, presets),
    { mode: 'default', label: 'Prompt', presetId: null, customText: '' }
  );

  assert.deepEqual(
    conversationPromptBody({ prompt_preset_id: null, system_prompt: null }, 'create'),
    {}
  );
  assert.deepEqual(
    conversationPromptBody({ prompt_preset_id: null, system_prompt: null }, 'patch'),
    { prompt_preset_id: null, system_prompt: null }
  );
  assert.deepEqual(
    conversationPromptBody({ prompt_preset_id: ' p1 ', system_prompt: null }, 'create'),
    { prompt_preset_id: 'p1' }
  );
  assert.deepEqual(
    conversationPromptBody({ prompt_preset_id: null, system_prompt: '  Custom  ' }, 'patch'),
    { system_prompt: 'Custom' }
  );
});
