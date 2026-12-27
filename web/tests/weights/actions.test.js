import assert from 'node:assert/strict';
import test from 'node:test';
import { actionRequest } from '../../src/lib/weights/actions.js';

test('a Hub repository download uses its own repo, name, license, and shards', () => {
  const files = ['a.gguf', 'b.gguf'];
  const row = { id: 'variant', repo: 'two/Model-GGUF', files, size_bytes: 40, quantization: 'Q4' };
  const hubRepo = { name: 'Model', license: 'mit' };
  assert.deepEqual(actionRequest('download', row, hubRepo), {
    path: '/api/weights/download',
    options: {
      method: 'POST',
      body: {
        repo: row.repo,
        display_name: 'Model',
        files,
        size_bytes: 40,
        quantization: 'Q4',
        license: 'mit'
      }
    }
  });
  assert.equal(actionRequest('pause', row, hubRepo).path, '/api/weights/variant/pause');
  assert.deepEqual(actionRequest('unload', row), {
    path: '/api/weights/unload',
    options: { method: 'POST' }
  });
  assert.deepEqual(actionRequest('unload', row, hubRepo), {
    path: '/api/weights/unload',
    options: { method: 'POST' }
  });
});
