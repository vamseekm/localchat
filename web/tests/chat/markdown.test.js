// Verify streaming-safe Markdown block and inline parsing for chat replies.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { parseMarkdown } from '../../src/lib/chat/markdown.js';

test('parses headings, paragraphs, inline styles, and safe links', () => {
  const blocks = parseMarkdown([
    '### Recommended pragmas',
    '',
    'Use `WAL` with **PASSIVE** checkpoints, *normal* sync, ~~old~~ notes, and [SQLite](https://sqlite.org/wal.html).'
  ].join('\n'));

  assert.deepEqual(blocks, [
    { type: 'heading', level: 3, runs: [{ type: 'text', text: 'Recommended pragmas' }] },
    {
      type: 'paragraph',
      runs: [
        { type: 'text', text: 'Use ' },
        { type: 'code', text: 'WAL' },
        { type: 'text', text: ' with ' },
        { type: 'strong', text: 'PASSIVE' },
        { type: 'text', text: ' checkpoints, ' },
        { type: 'em', text: 'normal' },
        { type: 'text', text: ' sync, ' },
        { type: 'strike', text: 'old' },
        { type: 'text', text: ' notes, and ' },
        { type: 'link', text: 'SQLite', href: 'https://sqlite.org/wal.html' },
        { type: 'text', text: '.' }
      ]
    }
  ]);
});

test('parses closed and streaming-open fenced code blocks without altering inner markers', () => {
  const closed = parseMarkdown('```sql\nPRAGMA journal_mode = WAL;\n-- **keep**\n```');
  assert.deepEqual(closed, [
    { type: 'code', language: 'sql', code: 'PRAGMA journal_mode = WAL;\n-- **keep**' }
  ]);

  const streaming = parseMarkdown('```rust\nfn main() {\n    println!("hi");');
  assert.deepEqual(streaming, [
    { type: 'code', language: 'rust', code: 'fn main() {\n    println!("hi");' }
  ]);
});

test('parses unordered lists, ordered lists, blockquotes, and tables', () => {
  const blocks = parseMarkdown([
    '- First **item**',
    '- Second `code`',
    '',
    '1. Step one',
    '2. Step two',
    '',
    '> Keep passive checkpoints during streaming.',
    '',
    '| Mode | Blocks writers |',
    '| --- | --- |',
    '| `PASSIVE` | No |',
    '| `TRUNCATE` | Yes |'
  ].join('\n'));

  assert.deepEqual(blocks, [
    {
      type: 'list',
      ordered: false,
      items: [
        [{ type: 'text', text: 'First ' }, { type: 'strong', text: 'item' }],
        [{ type: 'text', text: 'Second ' }, { type: 'code', text: 'code' }]
      ]
    },
    {
      type: 'list',
      ordered: true,
      items: [
        [{ type: 'text', text: 'Step one' }],
        [{ type: 'text', text: 'Step two' }]
      ]
    },
    {
      type: 'blockquote',
      runs: [{ type: 'text', text: 'Keep passive checkpoints during streaming.' }]
    },
    {
      type: 'table',
      headers: [[{ type: 'text', text: 'Mode' }], [{ type: 'text', text: 'Blocks writers' }]],
      rows: [
        [[{ type: 'code', text: 'PASSIVE' }], [{ type: 'text', text: 'No' }]],
        [[{ type: 'code', text: 'TRUNCATE' }], [{ type: 'text', text: 'Yes' }]]
      ]
    }
  ]);
});

test('keeps unsafe link protocols and unclosed inline markers as plain text', () => {
  const blocks = parseMarkdown('Try [click](javascript:alert(1)) and **partial bold with `code');
  assert.deepEqual(blocks, [
    {
      type: 'paragraph',
      runs: [{ type: 'text', text: 'Try [click](javascript:alert(1)) and **partial bold with `code' }]
    }
  ]);
});
