// Unit tests for conversation export fetch, filename decoding, UTC formatting, and print helpers.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  derivePdfFilename,
  exportConversation,
  filenameStem,
  formatUtcTimestamp,
  parseContentDispositionFilename
} from '../../src/lib/chat/export.js';

test('parseContentDispositionFilename decodes RFC 5987 UTF-8, quoted ASCII, and safe fallbacks', () => {
  assert.equal(
    parseContentDispositionFilename(
      'attachment; filename="sqlite-wal.md"; filename*=UTF-8\'\'sqlite-wal.md',
      'conversation.md'
    ),
    'sqlite-wal.md'
  );
  assert.equal(
    parseContentDispositionFilename(
      'attachment; filename="conversation.md"; filename*=UTF-8\'\'%E6%9D%B1%E4%BA%AC%E6%97%85%E8%A1%8C.md',
      'conversation.md'
    ),
    '東京旅行.md'
  );
  assert.equal(
    parseContentDispositionFilename('attachment; filename="notes-2026.html"', 'conversation.html'),
    'notes-2026.html'
  );
  assert.equal(
    parseContentDispositionFilename('attachment; filename="../../etc/passwd"', 'conversation.md'),
    'passwd'
  );
  assert.equal(
    parseContentDispositionFilename('attachment; filename*=UTF-8\'\'%E0%A4%A', 'conversation.md'),
    'conversation.md'
  );
  assert.equal(parseContentDispositionFilename(null, 'conversation.md'), 'conversation.md');
  assert.equal(parseContentDispositionFilename('', 'conversation.html'), 'conversation.html');
});

test('derivePdfFilename and filenameStem normalize extensions cleanly', () => {
  assert.equal(derivePdfFilename('sqlite-wal.html'), 'sqlite-wal.pdf');
  assert.equal(derivePdfFilename('notes.HTML'), 'notes.pdf');
  assert.equal(derivePdfFilename('plain'), 'plain.pdf');
  assert.equal(derivePdfFilename(''), 'conversation.pdf');

  assert.equal(filenameStem('sqlite-wal.md'), 'sqlite-wal');
  assert.equal(filenameStem('sqlite-wal.html'), 'sqlite-wal');
  assert.equal(filenameStem('sqlite-wal.pdf'), 'sqlite-wal');
  assert.equal(filenameStem(''), 'conversation');
});

test('formatUtcTimestamp matches backend UTC civil-date formatting', () => {
  assert.equal(formatUtcTimestamp(0), '1970-01-01 00:00 UTC');
  assert.equal(formatUtcTimestamp(1709217300000), '2024-02-29 14:35 UTC');
});

test('exportConversation maps markdown, html, and pdf requests and propagates HTTP errors', async () => {
  /** @type {string[]} */
  const urls = [];
  const originalFetch = globalThis.fetch;
  globalThis.fetch = /** @type {typeof fetch} */ (async (input) => {
    const url = String(input);
    urls.push(url);
    if (url.includes('missing')) {
      return new Response('Conversation not found', { status: 404, statusText: 'Not Found' });
    }
    if (url.includes('format=html&mode=print')) {
      return new Response('<!DOCTYPE html><html data-print="true"></html>', {
        status: 200,
        headers: {
          'Content-Type': 'text/html; charset=utf-8',
          'Content-Disposition':
            'attachment; filename="budget-plan.html"; filename*=UTF-8\'\'budget-plan.html'
        }
      });
    }
    if (url.includes('format=html')) {
      return new Response('<!DOCTYPE html><html></html>', {
        status: 200,
        headers: {
          'Content-Type': 'text/html; charset=utf-8',
          'Content-Disposition':
            'attachment; filename="budget-plan.html"; filename*=UTF-8\'\'budget-plan.html'
        }
      });
    }
    return new Response('# Budget Plan\n', {
      status: 200,
      headers: {
        'Content-Type': 'text/markdown; charset=utf-8',
        'Content-Disposition':
          'attachment; filename="budget-plan.md"; filename*=UTF-8\'\'budget-plan.md'
      }
    });
  });

  try {
    const md = await exportConversation('conv/1', 'markdown');
    assert.equal(md.filename, 'budget-plan.md');
    assert.equal(md.slug, 'budget-plan');
    assert.equal(md.text, '# Budget Plan\n');

    const html = await exportConversation('conv/1', 'html');
    assert.equal(html.filename, 'budget-plan.html');
    assert.equal(html.slug, 'budget-plan');
    assert.equal(html.text, '<!DOCTYPE html><html></html>');

    const pdf = await exportConversation('conv/1', 'pdf');
    assert.equal(pdf.filename, 'budget-plan.pdf');
    assert.equal(pdf.slug, 'budget-plan');
    assert.ok(pdf.text.includes('data-print="true"'));

    assert.deepEqual(urls, [
      '/api/conversations/conv%2F1/export?format=markdown',
      '/api/conversations/conv%2F1/export?format=html',
      '/api/conversations/conv%2F1/export?format=html&mode=print'
    ]);

    await assert.rejects(
      exportConversation('missing', 'markdown'),
      /Conversation not found/
    );
  } finally {
    globalThis.fetch = originalFetch;
  }
});
