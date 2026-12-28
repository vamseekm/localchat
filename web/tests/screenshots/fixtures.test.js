// Verify seeded README screenshot fixtures stay valid, mathematically exact, and free of private paths.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { parseMarkdown } from '../../src/lib/chat/markdown.js';
import { parseReplySegments } from '../../src/lib/chat/protocol.js';
import { formatRunOutput } from '../../src/lib/chat/sandbox.js';
import {
  STORAGE_PATH,
  buildSavingsPythonRecord,
  createScreenshotFixtures
} from '../../scripts/screenshot-fixtures.mjs';

test('seeded fixtures use generic storage path and zero em dashes', () => {
  const fixtures = createScreenshotFixtures(Date.UTC(2026, 4, 15, 14, 0, 0));
  assert.equal(fixtures.settings.storage_path, STORAGE_PATH);
  assert.ok(STORAGE_PATH.startsWith('~/'), 'storage path must stay generic');
  assert.doesNotMatch(STORAGE_PATH, /\/Users\/|\/home\/|[A-Za-z]:\\/);

  const serialized = JSON.stringify(fixtures);
  assert.ok(!serialized.includes('\u2014'), 'fixtures must not contain em dashes');
  assert.doesNotMatch(serialized, /\/Users\/|\/home\//);
});

test('seeded conversations include numeric message IDs and valid Markdown/segment payloads', () => {
  const fixtures = createScreenshotFixtures(Date.UTC(2026, 4, 15, 14, 0, 0));
  assert.ok(fixtures.conversations.length >= 5);

  for (const summary of fixtures.conversations) {
    const detail = fixtures.conversationDetails[summary.id];
    assert.ok(detail, `missing detail for ${summary.id}`);
    assert.ok(detail.messages.length >= 2, `expected at least one turn in ${summary.id}`);
    for (const message of detail.messages) {
      assert.equal(typeof message.id, 'number', `message in ${summary.id} must have numeric id`);
      assert.ok(message.content.trim().length > 0);
    }
  }

  // Lisbon reply: collapsible thinking + Markdown headings, list, and budget table.
  const lisbonAssistant = fixtures.conversationDetails['lisbon-trip'].messages[1];
  const lisbonParsed = parseReplySegments(lisbonAssistant.content);
  assert.equal(lisbonParsed.segments[0]?.type, 'thinking');
  const lisbonBlocks = parseMarkdown(lisbonParsed.answerText);
  assert.ok(lisbonBlocks.some(block => block.type === 'table'));
  assert.ok(lisbonBlocks.some(block => block.type === 'list'));

  // Kyoto reply: cited web sources with safe https URLs.
  const kyotoAssistant = fixtures.conversationDetails['kyoto-blossoms'].messages[1];
  assert.ok(Array.isArray(kyotoAssistant.sources) && kyotoAssistant.sources.length >= 3);
  for (const source of kyotoAssistant.sources) {
    assert.match(source.url, /^https:\/\//);
    assert.ok(source.title.length > 0);
  }

  // Neighbor note: uses an existing prompt preset ID.
  const neighborConv = fixtures.conversationDetails['neighbor-note'];
  assert.ok(fixtures.promptPresets.some(preset => preset.id === neighborConv.prompt_preset_id));
});

test('monthly savings Python sandbox fixture matches exact compound-interest math', () => {
  const monthly = 450;
  const rate = 0.045 / 12;
  const months = 5 * 12;
  let balance = 0;
  for (let i = 0; i < months; i++) {
    balance = balance * (1 + rate) + monthly;
  }
  const contributed = monthly * months;
  const interest = balance - contributed;
  const fmt = new Intl.NumberFormat('en-US', { minimumFractionDigits: 2, maximumFractionDigits: 2 });

  const expectedContributed = `$${fmt.format(contributed)}`;
  const expectedInterest = `$${fmt.format(interest)}`;
  const expectedTotal = `$${fmt.format(balance)}`;

  const record = buildSavingsPythonRecord();
  const formatted = formatRunOutput(record);
  assert.equal(formatted.isError, false);
  assert.ok(formatted.text.includes(expectedContributed));
  assert.ok(formatted.text.includes(expectedInterest));
  assert.ok(formatted.text.includes(expectedTotal));

  const fixtures = createScreenshotFixtures(Date.UTC(2026, 4, 15, 14, 0, 0));
  const savingsAssistant = fixtures.conversationDetails['monthly-savings'].messages[1];
  const parsed = parseReplySegments(savingsAssistant.content);
  assert.equal(parsed.segments[0]?.type, 'python');
  assert.ok(parsed.answerText.includes(expectedContributed));
  assert.ok(parsed.answerText.includes(expectedInterest));
  assert.ok(parsed.answerText.includes(expectedTotal));
});

test('seeded weights and Hugging Face hub fixtures cover active, downloading, paused, local, memory-fit, and expanded states', () => {
  const fixtures = createScreenshotFixtures(Date.UTC(2026, 4, 15, 14, 0, 0));
  assert.equal(fixtures.hostMemory.kind, 'unified');
  assert.ok(fixtures.hostMemory.usable_bytes > 0);
  assert.equal(fixtures.settings.context_length, 16384);
  assert.equal(fixtures.settings.max_output_tokens, 4096);
  assert.equal(fixtures.settings.kv_cache_quant, 'q8_0');

  const variants = fixtures.weights.flatMap(model => model.variants);
  assert.ok(variants.some(v => v.active && v.download.state === 'downloaded'));
  assert.ok(variants.some(v => v.download.state === 'downloading'));
  assert.ok(variants.some(v => v.download.state === 'paused'));
  assert.ok(variants.some(v => v.source === 'local' && v.local_path?.startsWith('~/')));
  assert.ok(variants.every(v => v.fit && v.fit.budget_bytes === fixtures.hostMemory.usable_bytes));
  assert.ok(fixtures.hubRepos.length >= 3);

  const primaryRepo = fixtures.hubRepos[0].repo;
  const detail = fixtures.hubDetails[primaryRepo];
  assert.ok(detail, `missing hub details for ${primaryRepo}`);
  assert.ok(detail.card && detail.card.summary.length > 0);
  assert.ok(detail.variants.length >= 2);
  assert.ok(detail.variants.some(v => v.fit?.level === 'fits'));
  assert.ok(detail.variants.some(v => v.fit?.level === 'tight'));
  assert.ok(detail.variants.some(v => v.fit?.level === 'too_large'));
});
