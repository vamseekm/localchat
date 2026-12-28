// Verify flat syntax highlighting token mapping, alias normalization, streaming safety, and text preservation.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { highlightCode } from '../../src/lib/chat/highlight.js';

/** Reconstruct plain source text from highlight spans and assert adjacent spans never repeat the same kind.
 * @param {{ kind: string; text: string }[]} spans */
function joinAndCheckSpans(spans) {
  for (let i = 1; i < spans.length; i++) {
    assert.notEqual(
      spans[i].kind,
      spans[i - 1].kind,
      `adjacent spans at ${i - 1} and ${i} must be merged`
    );
  }
  return spans.map(span => span.text).join('');
}

test('highlights Python, Rust, SQL, and JavaScript into flat token kinds without losing text', () => {
  const py = 'def add(a, b):\n    # sum values\n    return a + b + 42 # "ok"';
  const pySpans = highlightCode(py, 'python');
  assert.equal(joinAndCheckSpans(pySpans), py);
  assert.ok(pySpans.some(span => span.kind === 'keyword' && span.text === 'def'));
  assert.ok(pySpans.some(span => span.kind === 'fn' && span.text === 'add'));
  assert.ok(pySpans.some(span => span.kind === 'comment' && span.text.includes('# sum values')));
  assert.ok(pySpans.some(span => span.kind === 'literal' && span.text === '42'));

  const rs = 'fn main() {\n    let msg = "hi";\n    println!("{msg}");\n}';
  const rsSpans = highlightCode(rs, 'rust');
  assert.equal(joinAndCheckSpans(rsSpans), rs);
  assert.ok(rsSpans.some(span => span.kind === 'keyword' && span.text === 'fn'));
  assert.ok(rsSpans.some(span => span.kind === 'fn' && span.text === 'main'));
  assert.ok(rsSpans.some(span => span.kind === 'fn' && span.text === 'println!'));
  assert.ok(rsSpans.some(span => span.kind === 'string' && span.text === '"hi"'));

  const sql = 'SELECT count(*) FROM messages WHERE id > 10;';
  const sqlSpans = highlightCode(sql, 'sql');
  assert.equal(joinAndCheckSpans(sqlSpans), sql);
  assert.ok(sqlSpans.some(span => span.kind === 'keyword' && span.text === 'SELECT'));
  assert.ok(sqlSpans.some(span => span.kind === 'literal' && span.text === '10'));

  const js = 'const msg = `hello ${name + 1}`;';
  const jsSpans = highlightCode(js, 'js');
  assert.equal(joinAndCheckSpans(jsSpans), js);
  assert.ok(jsSpans.some(span => span.kind === 'keyword' && span.text === 'const'));
  assert.ok(jsSpans.some(span => span.kind === 'string' && span.text.includes('hello ')));
  assert.ok(jsSpans.some(span => span.kind === '' && span.text.includes('name')));
  assert.ok(jsSpans.some(span => span.kind === 'literal' && span.text === '1'));
});

test('normalizes language aliases to their registered grammars', () => {
  assert.deepEqual(highlightCode('print(1)', 'python3'), highlightCode('print(1)', 'python'));
  assert.deepEqual(highlightCode('print(1)', '  PYTHON  '), highlightCode('print(1)', 'python'));
  assert.deepEqual(highlightCode('let x = 1;', 'rs'), highlightCode('let x = 1;', 'rust'));
  assert.deepEqual(highlightCode('echo "hi"', 'zsh'), highlightCode('echo "hi"', 'bash'));
  assert.deepEqual(highlightCode('int main() { return 0; }', 'c++'), highlightCode('int main() { return 0; }', 'cpp'));
  assert.deepEqual(highlightCode('<div class="a">hi</div>', 'svelte'), highlightCode('<div class="a">hi</div>', 'markup'));
  assert.deepEqual(highlightCode('{"a": 1}', 'jsonc'), highlightCode('{"a": 1}', 'json'));
});

test('bypasses highlighting for empty, plain text, and unregistered languages', () => {
  const sample = 'let x = 42; // keep plain';
  for (const lang of ['', '   ', 'text', 'txt', 'plain', 'plaintext', 'TEXT', 'unknown-lang']) {
    assert.deepEqual(highlightCode(sample, lang), [{ kind: '', text: sample }]);
  }
  assert.deepEqual(highlightCode('', 'python'), []);
  assert.deepEqual(highlightCode('', ''), []);
});

test('preserves partial streaming code and HTML-like strings verbatim without escaping', () => {
  const partial = 'fn stream(s: &str) {\n    let x = "unterminated string\n    println!("ok';
  const partialSpans = highlightCode(partial, 'rust');
  assert.equal(joinAndCheckSpans(partialSpans), partial);

  const htmlPayload = 'const x = "<img src=x onerror=alert(1)>"; // </script>';
  const payloadSpans = highlightCode(htmlPayload, 'javascript');
  assert.equal(joinAndCheckSpans(payloadSpans), htmlPayload);
  assert.ok(payloadSpans.some(span => span.kind === 'string' && span.text === '"<img src=x onerror=alert(1)>"'));
  assert.ok(payloadSpans.some(span => span.kind === 'comment' && span.text === '// </script>'));
});
