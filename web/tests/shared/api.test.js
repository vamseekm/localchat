import assert from 'node:assert/strict';
import test from 'node:test';
import { requestJson } from '../../src/lib/shared/api.js';

test('sends a JSON change and reads the saved value', async (t) => {
  t.mock.method(globalThis, 'fetch', async (/** @type {string} */ path, /** @type {{method: string, headers: Headers, body: string}} */ options) => {
    assert.equal(path, '/api/settings');
    assert.equal(options.method, 'PATCH');
    assert.equal(options.headers.get('Content-Type'), 'application/json');
    return Response.json(JSON.parse(options.body));
  });
  assert.deepEqual(await requestJson('/api/settings', { method: 'PATCH', body: { think: true } }), { think: true });
});

test('reports the plain text from a failed request', async (t) => {
  t.mock.method(globalThis, 'fetch', async () => new Response('Download active', { status: 409 }));
  await assert.rejects(requestJson('/api/weights'), { message: 'Download active' });
});
