// Use the same saved and partial replies as the Rust protocol suite.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { parseReply, readReply } from '../../src/lib/chat/protocol.js';

test('thinking and answer match the Rust protocol examples', () => {
  const rust = readFileSync(new URL('../../../tests/protocol/tests/protocol.rs', import.meta.url), 'utf8');
  const examples = [...rust.matchAll(/let (\w+) = ParsedMessage::parse\(\s*("(?:[^"\\]|\\.)*"),?\s*\);([\s\S]*?)(?=\n\s*let |\n})/g)];
  assert.ok(examples.length >= 7);
  for (const [, name, input, checks] of examples) {
    const parsed = parseReply(JSON.parse(input));
    const answer = checks.match(/\.answer,\s*("(?:[^"\\]|\\.)*")/);
    const thought = checks.match(/\.thinking\.as_deref\(\),\s*Some\(("(?:[^"\\]|\\.)*")\)/);
    assert.ok(answer);
    assert.equal(parsed.answer, JSON.parse(answer[1]), name);
    assert.equal(parsed.thinking, thought ? JSON.parse(thought[1]) : '', name);
    assert.equal(parsed.open, checks.includes('assert!(' + name + '.thinking_open)'), name);
  }
});

test('reads UTF-8 and CRLF split at every byte', async () => {
  const bytes = new TextEncoder().encode(': hi\r\n\r\ndata: {"type":"token","data":"🌱"}\r\n\r\ndata: {"type":"done"}\n\n');
  const body = new ReadableStream({start(c) { for (const byte of bytes) c.enqueue(Uint8Array.of(byte)); c.close(); }});
  /** @type {string[]} */
  const tokens = [];
  await readReply(new Response(body), token => tokens.push(token));
  assert.deepEqual(tokens, ['🌱']);
});

test('reports stream errors and unexpected disconnects', async () => {
  /** @type {[string, RegExp][]} */
  const cases = [['data: {"type":"error","data":"failed"}\n\n', /failed/], ['', /ended/]];
  for (const [wire, error] of cases) {
    await assert.rejects(readReply(new Response(wire), () => {}), error);
  }
});

test('delivers research status and cited sources before tokens', async () => {
  const wire = [
    'data: {"type":"research_status","data":{"phase":"searching","detail":"rust 2024"}}',
    'data: {"type":"sources","data":[{"title":"Rust","url":"https://www.rust-lang.org"}]}',
    'data: {"type":"token","data":"Rust [1]."}',
    'data: {"type":"done"}'
  ].join('\n\n') + '\n\n';
  /** @type {string[]} */
  const tokens = [];
  /** @type {unknown[]} */
  const research = [];
  await readReply(new Response(wire), token => tokens.push(token), event => research.push(event));
  assert.deepEqual(tokens, ['Rust [1].']);
  assert.deepEqual(research, [
    { type: 'status', status: { phase: 'searching', detail: 'rust 2024' } },
    { type: 'sources', sources: [{ title: 'Rust', url: 'https://www.rust-lang.org' }] }
  ]);
});
