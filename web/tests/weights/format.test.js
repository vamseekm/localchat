import assert from 'node:assert/strict';
import test from 'node:test';
import {
  adjustFitForVision,
  auxiliaryRoleLabel,
  bytes,
  compactCount,
  contextLength,
  fitLabel,
  fitSummary,
  formatAge,
  formatHostMemory,
  localRowMeta,
  repoAuthor,
  repoScale,
  transferProgress,
  variantRank,
  visionRowMeta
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
      { active: false, download: { state: 'missing' } },
      { active: false, download: { state: 'failed', message: 'err' } },
      { active: false, download: { state: 'downloaded', size_bytes: 10 } },
      { active: true, download: { state: 'downloaded', size_bytes: 10 } },
      { active: false, download: { state: 'paused', downloaded_bytes: 1, total_bytes: 10 } },
      { active: false, download: { state: 'queued', position: 1, downloaded_bytes: 0, total_bytes: 10 } },
      { active: false, download: { state: 'downloading', downloaded_bytes: 1, total_bytes: 10, bytes_per_sec: 1 } }
    ].map(variant => variantRank(/** @type {any} */ (variant))),
    [7, 6, 5, 4, 3, 2, 1, 0]
  );

  assert.equal(
    localRowMeta(/** @type {any} */ ({ source: 'local', quantization: 'Q4_K_M', repo: '', files: ['a.gguf'] })),
    'Q4_K_M · Local'
  );
  assert.equal(
    localRowMeta(
      /** @type {any} */ ({
        source: 'local',
        quantization: 'Q4_K',
        repo: '',
        files: ['a-00001-of-00003.gguf', 'a-00002-of-00003.gguf', 'a-00003-of-00003.gguf']
      })
    ),
    'Q4_K · 3 shards · Local'
  );
  assert.equal(
    localRowMeta(
      /** @type {any} */ ({
        source: 'hub',
        quantization: 'Q4_K_M',
        repo: 'unsloth/Qwen3-8B-GGUF',
        files: ['a.gguf']
      })
    ),
    'Q4_K_M · unsloth'
  );
  assert.equal(
    localRowMeta(
      /** @type {any} */ ({
        source: 'hub',
        quantization: 'Q4_K_M',
        repo: 'unsloth/Qwen2.5-VL-7B-GGUF',
        files: ['a.gguf'],
        supports_vision: true
      })
    ),
    'Q4_K_M · unsloth · Vision'
  );
  assert.equal(
    localRowMeta(
      /** @type {any} */ ({
        source: 'local',
        quantization: 'Q4_K_M',
        repo: '',
        files: ['a.gguf'],
        vision_missing: true
      })
    ),
    'Q4_K_M · Local · Vision missing'
  );
  assert.equal(
    visionRowMeta({ quantization: 'F16', repo: 'unsloth/Qwen2.5-VL-7B-GGUF' }),
    'Vision · F16 · unsloth'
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

test('host memory header and additive memory-fit summaries format cleanly across hardware types', () => {
  const GB = 1024 ** 3;
  const MB = 1024 ** 2;

  assert.equal(formatHostMemory(null), '');
  assert.equal(
    formatHostMemory({
      kind: 'unified',
      total_ram_bytes: 36 * GB,
      gpu_memory_bytes: 27 * GB,
      usable_bytes: 27 * GB
    }),
    '27.0 GB usable · 36 GB unified'
  );
  assert.equal(
    formatHostMemory({
      kind: 'discrete_gpu',
      total_ram_bytes: 64 * GB,
      gpu_memory_bytes: 24 * GB,
      usable_bytes: 24 * GB
    }),
    '24.0 GB VRAM · 64 GB RAM'
  );
  assert.equal(
    formatHostMemory({
      kind: 'system_ram',
      total_ram_bytes: 32 * GB,
      gpu_memory_bytes: null,
      usable_bytes: Math.round(25.6 * GB)
    }),
    '25.6 GB usable · 32 GB RAM'
  );

  assert.equal(fitLabel({ level: 'fits', estimated_bytes: 1, weights_bytes: 1, kv_overhead_bytes: 0, budget_bytes: 10 }), 'Fits');
  assert.equal(fitLabel({ level: 'tight', estimated_bytes: 1, weights_bytes: 1, kv_overhead_bytes: 0, budget_bytes: 10 }), 'Tight');
  assert.equal(fitLabel({ level: 'too_large', estimated_bytes: 1, weights_bytes: 1, kv_overhead_bytes: 0, budget_bytes: 10 }), 'Too large');
  assert.equal(fitLabel(null), '');

  const unifiedHost = /** @type {const} */ ({
    kind: 'unified',
    total_ram_bytes: 36 * GB,
    gpu_memory_bytes: 27 * GB,
    usable_bytes: 27 * GB
  });
  assert.equal(
    fitSummary(
      {
        level: 'fits',
        weights_bytes: Math.round(18.6 * GB),
        kv_overhead_bytes: Math.round(3.16 * GB),
        estimated_bytes: Math.round(21.76 * GB),
        budget_bytes: 27 * GB
      },
      unifiedHost
    ),
    '18.6 GB weights + 3.2 GB KV & runtime = 21.8 GB of 27.0 GB usable'
  );

  // Small MB-scale weights stay readable without hiding units.
  assert.equal(
    fitSummary(
      {
        level: 'fits',
        weights_bytes: 508 * MB,
        kv_overhead_bytes: 853 * MB,
        estimated_bytes: 1361 * MB,
        budget_bytes: 27 * GB
      },
      unifiedHost
    ),
    '508 MB weights + 853 MB KV & runtime = 1.3 GB of 27.0 GB usable'
  );

  // Discrete GPU VRAM spill explains why a Tight model exceeds VRAM budget.
  const discreteHost = /** @type {const} */ ({
    kind: 'discrete_gpu',
    total_ram_bytes: 64 * GB,
    gpu_memory_bytes: 12 * GB,
    usable_bytes: 12 * GB
  });
  assert.equal(
    fitSummary(
      {
        level: 'tight',
        weights_bytes: Math.round(18.6 * GB),
        kv_overhead_bytes: Math.round(3.2 * GB),
        estimated_bytes: Math.round(21.8 * GB),
        budget_bytes: 12 * GB
      },
      discreteHost
    ),
    '18.6 GB weights + 3.2 GB KV & runtime = 21.8 GB (exceeds 12.0 GB VRAM; spills to RAM)'
  );
  assert.equal(
    fitSummary(
      {
        level: 'fits',
        weights_bytes: 5 * GB,
        kv_overhead_bytes: 2 * GB,
        estimated_bytes: 7 * GB,
        budget_bytes: 12 * GB
      },
      discreteHost
    ),
    '5.0 GB weights + 2.0 GB KV & runtime = 7.0 GB of 12.0 GB VRAM'
  );

  // Vision bytes appear explicitly and keep totals visibly additive.
  assert.equal(
    fitSummary(
      {
        level: 'fits',
        weights_bytes: Math.round(15.2 * GB),
        vision_bytes: Math.round(1.1 * GB),
        kv_overhead_bytes: Math.round(3.04 * GB),
        estimated_bytes: Math.round(19.34 * GB),
        budget_bytes: 27 * GB
      },
      unifiedHost
    ),
    '15.2 GB weights + 1.1 GB Vision + 3.0 GB KV & runtime = 19.3 GB of 27.0 GB usable'
  );

  const baseFit = {
    level: /** @type {const} */ ('fits'),
    weights_bytes: Math.round(21.5 * GB),
    vision_bytes: 0,
    kv_overhead_bytes: Math.round(1.0 * GB),
    estimated_bytes: Math.round(22.5 * GB),
    budget_bytes: 27 * GB
  };
  const withVision = adjustFitForVision(baseFit, Math.round(1.5 * GB), unifiedHost);
  assert.ok(withVision);
  assert.equal(withVision.level, 'tight');
  assert.equal(withVision.vision_bytes, Math.round(1.5 * GB));
  // Calling adjustFitForVision with the same vision bytes is idempotent.
  assert.deepEqual(adjustFitForVision(withVision, Math.round(1.5 * GB), unifiedHost), withVision);
  // Toggling Vision back off restores the original weights-only fit.
  const withoutVision = adjustFitForVision(withVision, 0, unifiedHost);
  assert.deepEqual(withoutVision, baseFit);
});
