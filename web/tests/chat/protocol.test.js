// Use the same saved and partial replies as the Rust protocol suite.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { parseReply, parseReplySegments, readReply } from '../../src/lib/chat/protocol.js';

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

test('splits multi-step thinking, python_run records, and answer segments', () => {
  const record = {
    code: 'print(2 ** 16)',
    status: 'completed',
    stdout: '65536\n',
    stderr: '',
    result: null,
    duration_ms: 2,
    truncated: false
  };
  const raw = `<think>Compute power</think>\n<python_run>${JSON.stringify(record)}</python_run>\n<think>Verify</think>\nResult is **65536**.`;
  const parsed = parseReplySegments(raw);
  assert.deepEqual(parsed.segments, [
    { type: 'thinking', text: 'Compute power', open: false },
    { type: 'python', record },
    { type: 'thinking', text: 'Verify', open: false },
    { type: 'answer', text: 'Result is **65536**.' }
  ]);
  assert.equal(parsed.answerText, 'Result is **65536**.');
});

test('hides partial streaming tags and skips malformed python_run blocks', () => {
  assert.deepEqual(parseReplySegments('<thi').segments, [
    { type: 'thinking', text: '', open: true }
  ]);
  assert.deepEqual(parseReplySegments('Answer<python_r').segments, [
    { type: 'answer', text: 'Answer' }
  ]);
  assert.deepEqual(parseReplySegments('Answer<python_run>{"code":"1+1"').segments, [
    { type: 'answer', text: 'Answer' }
  ]);
  assert.deepEqual(parseReplySegments('<python_run>{bad json}</python_run>Done').segments, [
    { type: 'answer', text: 'Done' }
  ]);
  assert.deepEqual(parseReplySegments('Plan</think>\nFinal').segments, [
    { type: 'thinking', text: 'Plan', open: false },
    { type: 'answer', text: 'Final' }
  ]);
});
