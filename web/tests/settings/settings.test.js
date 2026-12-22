import assert from 'node:assert/strict';
import test from 'node:test';
import { defaults, step } from '../../src/lib/settings/editor.js';

test('defaults enable thinking and Auto Python execution', () => {
  assert.equal(defaults.auto_load_last_weights, true);
  assert.equal(defaults.enable_thinking, true);
  assert.equal(defaults.enable_python, true);
});

test('steps round and clamp at the Settings limits', () => {
  assert.equal(step('temperature', 0.7, 1), 0.8);
  assert.equal(step('temperature', 2, 1), 2);
  assert.equal(step('temperature', 0, -1), 0);
  assert.equal(step('top_p', 0.9, 1), 0.95);
  assert.equal(step('top_p', 1, 1), 1);
  assert.equal(step('top_p', 0.1, -1), 0.1);
});
