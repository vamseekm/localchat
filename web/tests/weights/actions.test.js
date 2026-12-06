import assert from 'node:assert/strict';
import test from 'node:test';
import { actionRequest } from '../../src/lib/weights/actions.js';

test('a merged precision uses its own uploader, license and all shards', () => {
  const files = ['a.gguf', 'b.gguf'];
  const row = { id: 'variant', repo: 'two/model', files, size_bytes: 40, quantization: 'Q4' };
  const group = { display_name: 'Model', sources: [
    { repo: 'one/model', license: 'other' }, { repo: row.repo, license: 'mit' }
  ] };
  assert.deepEqual(actionRequest('download', row, group), {
    path: '/api/weights/download', options: { method: 'POST', body: {
      repo: row.repo, display_name: 'Model', files, size_bytes: 40, quantization: 'Q4', license: 'mit'
    } }
  });
  assert.equal(actionRequest('pause', row, group).path, '/api/weights/variant/pause');
});
