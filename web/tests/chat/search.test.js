import assert from 'node:assert/strict';
import test from 'node:test';
import {
  SEARCH_DEBOUNCE_MS,
  SEARCH_MAX_QUERY_CHARS,
  buildSearchUrl,
  hasSnippet,
  normalizeSearchQuery,
  plainSpans,
  searchConversations
} from '../../src/lib/chat/search.js';

test('normalizes search queries cleanly and enforces Unicode character cap', () => {
  assert.equal(SEARCH_DEBOUNCE_MS, 150);
  assert.equal(SEARCH_MAX_QUERY_CHARS, 200);

  assert.equal(normalizeSearchQuery(''), '');
  assert.equal(normalizeSearchQuery('   \t\n  '), '');
  assert.equal(normalizeSearchQuery('  SQLite WAL  '), 'SQLite WAL');

  const overlong = 'é'.repeat(250);
  assert.equal(Array.from(normalizeSearchQuery(overlong)).length, 200);

  // Surrogate-pair characters are capped by Unicode code points without splitting pairs.
  const emojiOverlong = '🔍'.repeat(205);
  const capped = normalizeSearchQuery(emojiOverlong);
  assert.equal(Array.from(capped).length, 200);
  assert.ok(!capped.includes('\uFFFD'));
});

test('builds encoded search URLs and inspects hit snippets cleanly', () => {
  assert.equal(buildSearchUrl('SQLite WAL'), '/api/conversations/search?q=SQLite+WAL');
  assert.equal(buildSearchUrl('Q4_K_M', 10), '/api/conversations/search?q=Q4_K_M&limit=10');

  assert.deepEqual(plainSpans('SQLite WAL'), [{ text: 'SQLite WAL', matched: false }]);
  assert.deepEqual(plainSpans(''), []);

  assert.equal(
    hasSnippet({
      conversation: { id: 'c1', title: 'SQLite', updated_at: 1 },
      match_kind: 'title',
      matched_message_id: null,
      title_spans: [{ text: 'SQLite', matched: true }],
      snippet: []
    }),
    false
  );
  assert.equal(
    hasSnippet({
      conversation: { id: 'c1', title: 'SQLite', updated_at: 1 },
      match_kind: 'message',
      matched_message_id: 42,
      title_spans: [{ text: 'SQLite', matched: false }],
      snippet: [{ text: 'PASSIVE', matched: true }]
    }),
    true
  );
});

test('searchConversations requests /api/conversations/search with AbortSignal and propagates HTTP errors', async t => {
  const payload = {
    query: 'PASSIVE',
    results: [
      {
        conversation: { id: 'c1', title: 'SQLite WAL tuning', updated_at: 100 },
        match_kind: /** @type {const} */ ('message'),
        matched_message_id: 7,
        title_spans: [{ text: 'SQLite WAL tuning', matched: false }],
        snippet: [
          { text: 'Use ', matched: false },
          { text: 'PASSIVE', matched: true },
          { text: ' checkpoints', matched: false }
        ]
      }
    ],
    truncated: false
  };
  /** @type {{ path: string; signal: AbortSignal | null | undefined }[]} */
  const calls = [];
  const controller = new AbortController();

  t.mock.method(
    globalThis,
    'fetch',
    async (/** @type {string} */ path, /** @type {RequestInit} */ options) => {
      calls.push({ path, signal: options?.signal });
      if (path.includes('fail')) {
        return new Response('search unavailable', { status: 500 });
      }
      return Response.json(payload);
    }
  );

  const response = await searchConversations('PASSIVE', { limit: 20, signal: controller.signal });
  assert.deepEqual(response, payload);
  assert.equal(calls.length, 1);
  assert.equal(calls[0].path, '/api/conversations/search?q=PASSIVE&limit=20');
  assert.equal(calls[0].signal, controller.signal);

  await assert.rejects(
    () => searchConversations('fail'),
    /search unavailable/
  );
});
