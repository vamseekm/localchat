import assert from 'node:assert/strict';
import test from 'node:test';
import {bytes, transferProgress, groupMetadata, contextLength} from '../../src/lib/weights/format.js';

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
    transferProgress({state:'downloading', downloaded_bytes:done, total_bytes:total, bytes_per_sec:rate}, fallback);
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
  assert.equal(transferProgress({state:'paused', downloaded_bytes:5, total_bytes:null},10).status, 'Paused');
});

test('Hub metadata keeps ordered publisher summaries, counts and binary context lengths', () => {
  const source = {repo:'first/model', author:' first ', gated:false, license:'MIT'};
  const group = {id:'model',display_name:'Model',base_repo:null,total_downloads:354200,max_likes:1000,
    sources:[source, {...source, author:'first'}, {...source, author:'second',gated:true}]};
  assert.deepEqual(groupMetadata(group), {
    repo:'first/model', list:'by first +1 · 354.2K downloads · 1.0K likes',
    detail:'first/model · GGUF by first, second', stats:'354.2K downloads · 1.0K likes · MIT'
  });
  assert.equal(groupMetadata({...group, sources:[source]}).detail,'first/model');
  assert.equal(contextLength(131072),'128K');
  assert.equal(contextLength(32768),'32K');
  assert.equal(contextLength(1500000),'1M');
});
