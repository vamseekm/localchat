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

test('parses inline and block LaTeX math across paragraphs, lists, blockquotes, and tables', () => {
  const blocks = parseMarkdown([
    'Energy is $E = mc^2$ and product $a_i * b_j$ stays intact.',
    '$$\\sum_{i=1}^n i = \\frac{n(n+1)}{2}$$',
    'Next:',
    '$$',
    '\\begin{aligned}',
    'x &= 1 \\\\',
    'y &= 2',
    '\\end{aligned}',
    '$$',
    '',
    '- Inline $x^2$ and display $$\\int_0^1 x\\,dx$$',
    '',
    '> Quote with $\\alpha + \\beta$',
    '',
    '| Formula | Value |',
    '| --- | --- |',
    '| $2^3$ | $8$ |'
  ].join('\n'));

  assert.deepEqual(blocks, [
    {
      type: 'paragraph',
      runs: [
        { type: 'text', text: 'Energy is ' },
        { type: 'math', tex: 'E = mc^2', display: false },
        { type: 'text', text: ' and product ' },
        { type: 'math', tex: 'a_i * b_j', display: false },
        { type: 'text', text: ' stays intact.' }
      ]
    },
    { type: 'math', tex: '\\sum_{i=1}^n i = \\frac{n(n+1)}{2}' },
    { type: 'paragraph', runs: [{ type: 'text', text: 'Next:' }] },
    { type: 'math', tex: '\\begin{aligned}\nx &= 1 \\\\\ny &= 2\n\\end{aligned}' },
    {
      type: 'list',
      ordered: false,
      items: [[
        { type: 'text', text: 'Inline ' },
        { type: 'math', tex: 'x^2', display: false },
        { type: 'text', text: ' and display ' },
        { type: 'math', tex: '\\int_0^1 x\\,dx', display: true }
      ]]
    },
    {
      type: 'blockquote',
      runs: [
        { type: 'text', text: 'Quote with ' },
        { type: 'math', tex: '\\alpha + \\beta', display: false }
      ]
    },
    {
      type: 'table',
      headers: [[{ type: 'text', text: 'Formula' }], [{ type: 'text', text: 'Value' }]],
      rows: [[
        [{ type: 'math', tex: '2^3', display: false }],
        [{ type: 'math', tex: '8', display: false }]
      ]]
    }
  ]);
});

test('keeps multiple inline display formulas on one line separate and handles escaped dollars', () => {
  const blocks = parseMarkdown([
    '$$a$$ and $$b$$',
    '',
    'Escaped \\$5 and \\$x + y\\$ stay literal, while $\\$5 + \\$10 = \\$15$ and $a\\\\$ parse as math.'
  ].join('\n'));

  assert.deepEqual(blocks, [
    {
      type: 'paragraph',
      runs: [
        { type: 'math', tex: 'a', display: true },
        { type: 'text', text: ' and ' },
        { type: 'math', tex: 'b', display: true }
      ]
    },
    {
      type: 'paragraph',
      runs: [
        { type: 'text', text: 'Escaped $5 and $x + y$ stay literal, while ' },
        { type: 'math', tex: '\\$5 + \\$10 = \\$15', display: false },
        { type: 'text', text: ' and ' },
        { type: 'math', tex: 'a\\\\', display: false },
        { type: 'text', text: ' parse as math.' }
      ]
    }
  ]);
});

test('protects currency values, shell variables, and code spans from math parsing', () => {
  const blocks = parseMarkdown([
    'Compare $5 and $10, range $5-$10, ratio $100/$200, and env $HOME and $PATH.',
    '',
    'You save $27,000.00, earn $3,262.13, and reach $30,262.13.',
    '',
    'Costs $5 and formula $x + 1$, while $HOME uses $a + b$.',
    '',
    'Code `$x$` and `$$y$$` stay code.',
    '',
    '```tex',
    '$$x^2 + y^2 = z^2$$',
    '```'
  ].join('\n'));

  assert.deepEqual(blocks, [
    {
      type: 'paragraph',
      runs: [{ type: 'text', text: 'Compare $5 and $10, range $5-$10, ratio $100/$200, and env $HOME and $PATH.' }]
    },
    {
      type: 'paragraph',
      runs: [{ type: 'text', text: 'You save $27,000.00, earn $3,262.13, and reach $30,262.13.' }]
    },
    {
      type: 'paragraph',
      runs: [
        { type: 'text', text: 'Costs $5 and formula ' },
        { type: 'math', tex: 'x + 1', display: false },
        { type: 'text', text: ', while $HOME uses ' },
        { type: 'math', tex: 'a + b', display: false },
        { type: 'text', text: '.' }
      ]
    },
    {
      type: 'paragraph',
      runs: [
        { type: 'text', text: 'Code ' },
        { type: 'code', text: '$x$' },
        { type: 'text', text: ' and ' },
        { type: 'code', text: '$$y$$' },
        { type: 'text', text: ' stay code.' }
      ]
    },
    { type: 'code', language: 'tex', code: '$$x^2 + y^2 = z^2$$' }
  ]);
});

test('keeps streaming unclosed math and empty delimiters as readable plain text', () => {
  assert.deepEqual(parseMarkdown('Partial inline $x + '), [
    { type: 'paragraph', runs: [{ type: 'text', text: 'Partial inline $x + ' }] }
  ]);

  assert.deepEqual(parseMarkdown('Partial display $$x + y$'), [
    { type: 'paragraph', runs: [{ type: 'text', text: 'Partial display $$x + y$' }] }
  ]);

  assert.deepEqual(parseMarkdown('Intro\n$$\n\\sum_{i=1}^n i'), [
    { type: 'paragraph', runs: [{ type: 'text', text: 'Intro\n$$\n\\sum_{i=1}^n i' }] }
  ]);

  assert.deepEqual(parseMarkdown('$$$$\n\n$$\n$$'), [
    { type: 'paragraph', runs: [{ type: 'text', text: '$$$$' }] },
    { type: 'paragraph', runs: [{ type: 'text', text: '$$\n$$' }] }
  ]);

  assert.deepEqual(parseMarkdown('$$\nunclosed\n```py\nprint(1)\n```'), [
    { type: 'paragraph', runs: [{ type: 'text', text: '$$\nunclosed' }] },
    { type: 'code', language: 'py', code: 'print(1)' }
  ]);
});
