import assert from 'node:assert/strict';
import test from 'node:test';
import {
  formatRunOutput,
  formatRunPreview,
  isRunnablePython,
  runPython
} from '../../src/lib/chat/sandbox.js';

test('detects runnable Python code fences case-insensitively', () => {
  for (const lang of ['python', 'py', 'python3', 'Python', ' PY ']) {
    assert.equal(isRunnablePython(lang), true, lang);
  }
  for (const lang of ['', 'sql', 'rust', 'javascript', 'bash', 'pypy']) {
    assert.equal(isRunnablePython(lang), false, lang);
  }
});

test('posts Python source to /api/sandbox/run and forwards abort signal', async t => {
  const controller = new AbortController();
  const payload = {
    status: 'completed',
    stdout: '42\n',
    stderr: '',
    result: null,
    duration_ms: 4,
    truncated: false
  };
  t.mock.method(
    globalThis,
    'fetch',
    async (/** @type {string} */ path, /** @type {RequestInit} */ options) => {
      assert.equal(path, '/api/sandbox/run');
      assert.equal(options.method, 'POST');
      assert.equal(options.signal, controller.signal);
      assert.deepEqual(JSON.parse(String(options.body)), {
        language: 'python',
        code: 'print(6 * 7)'
      });
      return Response.json(payload);
    }
  );

  assert.deepEqual(await runPython('print(6 * 7)', controller.signal), payload);
});

test('forwards optional conversation_id to /api/sandbox/run when provided', async t => {
  const payload = {
    status: 'completed',
    stdout: '25\n',
    stderr: '',
    result: null,
    duration_ms: 2,
    truncated: false
  };
  t.mock.method(
    globalThis,
    'fetch',
    async (/** @type {string} */ path, /** @type {RequestInit} */ options) => {
      assert.equal(path, '/api/sandbox/run');
      assert.deepEqual(JSON.parse(String(options.body)), {
        language: 'python',
        code: 'print(25)',
        conversation_id: 'conv-42'
      });
      return Response.json(payload);
    }
  );

  assert.deepEqual(await runPython('print(25)', undefined, 'conv-42'), payload);
});

test('formats concise previews and full outputs across terminal statuses', () => {
  const ok = {
    status: /** @type {const} */ ('completed'),
    stdout: 'step 1\n28489.47\n',
    stderr: '',
    result: null,
    duration_ms: 3,
    truncated: false
  };
  assert.equal(formatRunPreview(ok), '28489.47');
  assert.deepEqual(formatRunOutput(ok), { text: 'step 1\n28489.47', isError: false });

  const expr = {
    status: /** @type {const} */ ('completed'),
    stdout: '28489.47\n',
    stderr: '',
    result: '28489.47',
    duration_ms: 2,
    truncated: true
  };
  assert.equal(formatRunPreview(expr), '28489.47');
  assert.deepEqual(formatRunOutput(expr), {
    text: '28489.47\n(output truncated)',
    isError: false
  });

  const timedOut = {
    status: /** @type {const} */ ('timed_out'),
    stdout: '',
    stderr: 'TimeoutError: execution exceeded 5000 ms',
    result: null,
    duration_ms: 5000,
    truncated: false
  };
  assert.equal(formatRunPreview(timedOut), 'Timed out');
  assert.deepEqual(formatRunOutput(timedOut), {
    text: 'TimeoutError: execution exceeded 5000 ms',
    isError: true
  });

  const failed = {
    status: /** @type {const} */ ('failed'),
    stdout: '',
    stderr: 'ZeroDivisionError: division by zero\nTraceback...',
    result: null,
    duration_ms: 1,
    truncated: false
  };
  assert.equal(formatRunPreview(failed), 'ZeroDivisionError: division by zero');
  assert.equal(formatRunOutput(failed).isError, true);

  const quiet = {
    status: /** @type {const} */ ('completed'),
    stdout: '',
    stderr: '',
    result: null,
    duration_ms: 1,
    truncated: false
  };
  assert.equal(formatRunPreview(quiet), '');
  assert.deepEqual(formatRunOutput(quiet), { text: '(no output)', isError: false });
});
