import assert from 'node:assert/strict';
import test from 'node:test';
import {
  auxiliaryRoleLabel,
  bytes,
  compactCount,
  contextLength,
  formatAge,
  repoAuthor,
  repoScale,
  transferProgress,
  variantRank
} from '../../src/lib/weights/format.js';

test('catalog sizes use binary units and native precision', () => {
  assert.equal(bytes(532_517_120), '508 MB');
  assert.equal(bytes(1_610_612_736), '1.5 GB');
  assert.equal(bytes(1024 ** 3), '1.0 GB');
  assert.equal(bytes(2560), '2 KB');
  assert.equal(bytes(1023), '1023 B');
});

test('download progress preserves the rate, time and total fallbacks', () => {
  /** @param {number} done @param {number|null} total @param {number} rate @param {number} [fallback] */
  const progress = (done, total, rate, fallback = 0) =>
    transferProgress({ state: 'downloading', downloaded_bytes: done, total_bytes: total, bytes_per_sec: rate }, fallback);
  const starter = progress(223_657_190, null, 19_293_798, 532_517_120);
  assert.equal(starter.amount, '213 MB / 508 MB · 42%');
  assert.equal(starter.status, '18.4 MB/s · <1m left');
  assert.equal(progress(9, 0, 0, 100).amount, '9 B / 0 B · 0%');
  assert.equal(progress(5, 9, 0).amount, '5 B / 9 B · 56%');
  assert.equal(progress(12, 9, 0).ratio, 1);
  assert.equal(progress(12, 9, 0).status, '0 B/s');
  assert.equal(progress(10, 10, 1024 ** 3).status, '1024.0 MB/s');
  assert.equal(progress(0, 61, 1).status, '1 B/s · 2m left');
  assert.equal(progress(0, 14 * 60 * 1024, 1024).status, '1 KB/s · 14m left');
  assert.equal(progress(0, 126 * 60, 1).status, '1 B/s · 2h 06m left');
  assert.equal(transferProgress({ state: 'paused', downloaded_bytes: 5, total_bytes: null }, 10).status, 'Paused');
  assert.equal(
    transferProgress({ state: 'queued', position: 2, downloaded_bytes: 5, total_bytes: 10 }, 10).status,
    'Queued #2'
  );
  assert.deepEqual(
    [
      { active: false, download: { state: 'not_downloaded' } },
      { active: false, download: { state: 'failed', message: 'err' } },
      { active: false, download: { state: 'downloaded', size_bytes: 10 } },
      { active: true, download: { state: 'downloaded', size_bytes: 10 } },
      { active: false, download: { state: 'paused', downloaded_bytes: 1, total_bytes: 10 } },
      { active: false, download: { state: 'queued', position: 1, downloaded_bytes: 0, total_bytes: 10 } },
      { active: false, download: { state: 'downloading', downloaded_bytes: 1, total_bytes: 10, bytes_per_sec: 1 } }
    ].map(variant => variantRank(/** @type {any} */ (variant))),
    [6, 5, 4, 3, 2, 1, 0]
  );
});

test('Hub publish age, scale, counts, author, and auxiliary role labels format cleanly', () => {
  const now = Date.parse('2026-12-22T12:00:00Z');
  assert.deepEqual(formatAge('2026-12-22T06:00:00Z', now), {
    label: 'Today', fresh: true, fullDate: 'Dec 22, 2026'
  });
  assert.deepEqual(formatAge('2026-12-18T10:00:00Z', now), {
    label: '4d ago', fresh: true, fullDate: 'Dec 18, 2026'
  });
  assert.deepEqual(formatAge('2026-08-13T10:00:00Z', now), {
    label: '4mo ago', fresh: false, fullDate: 'Aug 13, 2026'
  });
  assert.deepEqual(formatAge('2025-03-12T09:04:23Z', now), {
    label: 'Mar 2025', fresh: false, fullDate: 'Mar 12, 2025'
  });
  assert.equal(formatAge(null, now), null);
  assert.equal(repoScale({ parameters: '27.9B', context_length: 1_048_576 }), '27.9B · 1M');
  assert.equal(repoScale({ parameters: null, context_length: 131_072 }), '128K');
  assert.equal(compactCount(1_540_448), '1.5M');
  assert.equal(compactCount(203_115), '203.1K');
  assert.equal(repoAuthor('unsloth/Muse-Glimmer-1.5-30B-GGUF'), 'unsloth');
  assert.equal(auxiliaryRoleLabel('draft'), 'Draft');
  assert.equal(auxiliaryRoleLabel('vision'), 'Vision');
  assert.equal(auxiliaryRoleLabel('calibration'), 'Calibration');
  assert.equal(auxiliaryRoleLabel('adapter'), 'Adapter');
  assert.equal(contextLength(131072), '128K');
  assert.equal(contextLength(32768), '32K');
  assert.equal(contextLength(1500000), '1M');
});
