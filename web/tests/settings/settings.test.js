import assert from 'node:assert/strict';
import test from 'node:test';
import {
  PROMPT_PRESET_NAME_MAX,
  contextLengthOptions,
  conversationPromptBody,
  defaults,
  formatTokens,
  idleUnloadOptions,
  kvCacheOptions,
  maskApiKey,
  maxOutputOptions,
  promptExcerpt,
  resolvePromptDisplay,
  sortPromptPresets,
  step
} from '../../src/lib/settings/editor.js';

test('defaults enable thinking and Python execution and disable idle unload', () => {
  assert.equal(defaults.auto_load_last_weights, true);
  assert.equal(defaults.idle_unload_minutes, null);
  assert.equal(defaults.context_length, 8192);
  assert.equal(defaults.max_output_tokens, 4096);
  assert.equal(defaults.kv_cache_quant, 'f16');
  assert.equal(defaults.enable_thinking, true);
  assert.equal(defaults.enable_python, true);
  assert.equal(defaults.openai_api_enabled, false);
  assert.equal(defaults.openai_api_require_key, false);
  assert.equal(PROMPT_PRESET_NAME_MAX, 80);
  assert.deepEqual(idleUnloadOptions, [
    { label: 'Off', value: null },
    { label: '5m', value: 5 },
    { label: '15m', value: 15 },
    { label: '30m', value: 30 },
    { label: '1h', value: 60 }
  ]);
  assert.deepEqual(contextLengthOptions, [
    { label: '4K', value: 4096 },
    { label: '8K', value: 8192 },
    { label: '16K', value: 16384 },
    { label: '32K', value: 32768 },
    { label: '64K', value: 65536 },
    { label: '128K', value: 131072 }
  ]);
  assert.deepEqual(maxOutputOptions, [
    { label: '512', value: 512 },
    { label: '1K', value: 1024 },
    { label: '2K', value: 2048 },
    { label: '4K', value: 4096 },
    { label: '8K', value: 8192 },
    { label: 'Max', value: null }
  ]);
  assert.deepEqual(kvCacheOptions, [
    { label: 'FP16', value: 'f16' },
    { label: 'Q8_0', value: 'q8_0' },
    { label: 'Q4_0', value: 'q4_0' }
  ]);
  assert.equal(formatTokens(8192), '8,192');
  assert.equal(formatTokens(131072), '131,072');
  assert.equal(maskApiKey(null), '');
  assert.equal(maskApiKey('   '), '');
  assert.equal(maskApiKey('short-key'), '••••••••');
  assert.equal(
    maskApiKey('lc-8f3a111122223333444455556666777788889999aaaabbbbccccddddeeeec91d'),
    'lc-8f3a••••••••c91d'
  );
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
