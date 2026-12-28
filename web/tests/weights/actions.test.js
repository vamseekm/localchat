import assert from 'node:assert/strict';
import test from 'node:test';
import { actionRequest, visionActionRequest, visionDownloadRequest } from '../../src/lib/weights/actions.js';

test('a Hub repository download uses its own repo, name, license, shards, and optional Vision sidecar', () => {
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
  assert.deepEqual(
    actionRequest('download', row, hubRepo, {
      files: ['mmproj-F16.gguf'],
      size_bytes: 12,
      quantization: 'F16'
    }),
    {
      path: '/api/weights/download',
      options: {
        method: 'POST',
        body: {
          repo: row.repo,
          display_name: 'Model',
          files,
          size_bytes: 40,
          quantization: 'Q4',
          license: 'mit',
          vision_files: ['mmproj-F16.gguf'],
          vision_size_bytes: 12,
          vision_quantization: 'F16'
        }
      }
    }
  );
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

test('standalone Vision sidecar download and lifecycle actions target the canonical routes', () => {
  assert.deepEqual(
    visionDownloadRequest('two/Model-GGUF', 'Model', {
      files: ['mmproj-F16.gguf'],
      size_bytes: 1200,
      quantization: 'F16'
    }),
    {
      path: '/api/weights/vision/download',
      options: {
        method: 'POST',
        body: {
          repo: 'two/Model-GGUF',
          display_name: 'Model',
          files: ['mmproj-F16.gguf'],
          size_bytes: 1200,
          quantization: 'F16'
        }
      }
    }
  );
  assert.deepEqual(visionActionRequest('pause', 'hf-mmproj--two-f16--1234abcd'), {
    path: '/api/weights/hf-mmproj--two-f16--1234abcd/pause',
    options: { method: 'POST' }
  });
  assert.deepEqual(visionActionRequest('delete', 'hf-mmproj--two-f16--1234abcd'), {
    path: '/api/weights/hf-mmproj--two-f16--1234abcd',
    options: { method: 'DELETE' }
  });
});
