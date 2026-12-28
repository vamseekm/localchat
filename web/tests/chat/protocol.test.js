// Use the same saved and partial replies as the Rust protocol suite.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import {
  formatContextNotice,
  formatMcpArguments,
  formatMcpPreview,
  parseReply,
  parseReplySegments,
  readReply
} from '../../src/lib/chat/protocol.js';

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

test('delivers context usage frames and formats threshold and omission notices', async () => {
  const wire = [
    'data: {"type":"context","data":{"prompt_tokens":6420,"output_tokens":0,"context_limit":8192,"weights_context_limit":32768,"omitted_messages":0,"hit_output_limit":false}}',
    'data: {"type":"token","data":"Long reply"}',
    'data: {"type":"context","data":{"prompt_tokens":6420,"output_tokens":1096,"context_limit":8192,"weights_context_limit":32768,"omitted_messages":4,"hit_output_limit":true}}',
    'data: {"type":"done"}'
  ].join('\n\n') + '\n\n';

  /** @type {string[]} */
  const tokens = [];
  /** @type {import('../../src/lib/chat/protocol.js').ContextUsage[]} */
  const contexts = [];
  await readReply(
    new Response(wire),
    token => tokens.push(token),
    undefined,
    usage => contexts.push(usage)
  );
  assert.deepEqual(tokens, ['Long reply']);
  assert.equal(contexts.length, 2);
  assert.equal(contexts[0].output_tokens, 0);
  assert.equal(contexts[1].hit_output_limit, true);

  assert.equal(formatContextNotice(null), null);
  assert.equal(
    formatContextNotice({
      prompt_tokens: 6143,
      output_tokens: 0,
      context_limit: 8192,
      weights_context_limit: 32768,
      omitted_messages: 0,
      hit_output_limit: false
    }),
    null
  );
  assert.equal(
    formatContextNotice({
      prompt_tokens: 6144,
      output_tokens: 0,
      context_limit: 8192,
      weights_context_limit: 32768,
      omitted_messages: 0,
      hit_output_limit: false
    }),
    '6,144 / 8,192 tokens'
  );
  assert.equal(
    formatContextNotice({
      prompt_tokens: 4000,
      output_tokens: 500,
      context_limit: 8192,
      weights_context_limit: 32768,
      omitted_messages: 1,
      hit_output_limit: false
    }),
    '1 earlier message omitted · 4,500 / 8,192 tokens'
  );
  assert.equal(
    formatContextNotice(contexts[1]),
    '4 earlier messages omitted · 7,516 / 8,192 tokens'
  );
});

test('parses mcp_call segments, hides partial tags, formats previews, and delivers tool_status', async () => {
  const mcpRecord = {
    server_name: 'Filesystem',
    tool_name: 'read_file',
    arguments_json: '{"path":"notes.md"}',
    status: 'completed',
    output: 'First line of notes\nSecond line',
    duration_ms: 14,
    truncated: false
  };
  const failedRecord = {
    server_name: 'Slow',
    tool_name: 'wait',
    arguments_json: '{}',
    status: 'timed_out',
    output: '',
    duration_ms: 30000,
    truncated: false
  };
  const raw = `<think>Check file</think>\n<mcp_call>${JSON.stringify(mcpRecord)}</mcp_call>\n<mcp_call>${JSON.stringify(failedRecord)}</mcp_call>\nSummary done.`;
  const parsed = parseReplySegments(raw);
  assert.deepEqual(parsed.segments, [
    { type: 'thinking', text: 'Check file', open: false },
    { type: 'mcp', record: mcpRecord },
    { type: 'mcp', record: failedRecord },
    { type: 'answer', text: 'Summary done.' }
  ]);
  assert.equal(parsed.answerText, 'Summary done.');

  // Partial streaming prefix and incomplete/malformed tags stay hidden from visible answer text.
  assert.deepEqual(parseReplySegments('Answer<mcp_c').segments, [{ type: 'answer', text: 'Answer' }]);
  assert.deepEqual(parseReplySegments('Answer<mcp_call>{"server_name":"Fs"').segments, [
    { type: 'answer', text: 'Answer' }
  ]);
  assert.deepEqual(parseReplySegments('<mcp_call>{bad}</mcp_call>Clean').segments, [
    { type: 'answer', text: 'Clean' }
  ]);

  assert.equal(formatMcpPreview(mcpRecord), 'First line of notes');
  assert.equal(formatMcpPreview(failedRecord), 'Timed out');
  assert.equal(formatMcpArguments('{"path":"notes.md"}'), '{\n  "path": "notes.md"\n}');
  assert.equal(formatMcpArguments(''), '{}');

  const wire = [
    'data: {"type":"tool_status","data":{"server_name":"Filesystem","tool_name":"read_file"}}',
    'data: {"type":"token","data":"Done."}',
    'data: {"type":"done"}'
  ].join('\n\n') + '\n\n';
  /** @type {string[]} */
  const tokens = [];
  /** @type {unknown[]} */
  const toolStatuses = [];
  await readReply(
    new Response(wire),
    token => tokens.push(token),
    undefined,
    undefined,
    status => toolStatuses.push(status)
  );
  assert.deepEqual(tokens, ['Done.']);
  assert.deepEqual(toolStatuses, [{ server_name: 'Filesystem', tool_name: 'read_file' }]);
});

test('multi-segment reply parsing stays aligned with Rust ReplySegment edge cases', () => {
  // Empty thinking hidden, unclosed thinking preserved, orphaned </think> split,
  // and adjacent answer segments around malformed transport tags merged with blank line.
  assert.deepEqual(parseReplySegments('<think>\n  \n</think>\nVisible answer').segments, [
    { type: 'answer', text: 'Visible answer' }
  ]);
  assert.deepEqual(parseReplySegments('<think>Still reasoning</thi').segments, [
    { type: 'thinking', text: 'Still reasoning', open: true }
  ]);
  assert.deepEqual(parseReplySegments('Plan first</think>\nFinal answer').segments, [
    { type: 'thinking', text: 'Plan first', open: false },
    { type: 'answer', text: 'Final answer' }
  ]);
  assert.deepEqual(
    parseReplySegments('Intro\n<python_run>{bad json}</python_run>\n<mcp_call>{bad}</mcp_call>\nOutro').segments,
    [{ type: 'answer', text: 'Intro\n\nOutro' }]
  );
  assert.deepEqual(parseReplySegments('Trailing<python_r').segments, [
    { type: 'answer', text: 'Trailing' }
  ]);
});
