import assert from 'node:assert/strict';
import test from 'node:test';
import {
  MCP_SERVER_NAME_MAX,
  buildMcpEnvPatches,
  formatArgsText,
  formatMcpServerMeta,
  formatMcpToolCount,
  mcpTimeoutOptions,
  parseArgsText,
  parseMcpJsonSnippet,
  sortMcpServers
} from '../../src/lib/settings/mcp.js';

test('MCP defaults, sorting, tool count, and row metadata formatting stay consistent', () => {
  assert.equal(MCP_SERVER_NAME_MAX, 80);
  assert.deepEqual(mcpTimeoutOptions, [
    { label: '15s', value: 15 },
    { label: '30s', value: 30 },
    { label: '60s', value: 60 },
    { label: '120s', value: 120 }
  ]);

  const sorted = sortMcpServers([
    { name: 'Notes', created_at: 2 },
    { name: 'filesystem', created_at: 3 },
    { name: 'notes', created_at: 1 }
  ]);
  assert.deepEqual(
    sorted.map(s => `${s.name}:${s.created_at}`),
    ['filesystem:3', 'notes:1', 'Notes:2']
  );

  assert.equal(formatMcpToolCount(0), '0 tools');
  assert.equal(formatMcpToolCount(1), '1 tool');
  assert.equal(formatMcpToolCount(6), '6 tools');

  assert.equal(
    formatMcpServerMeta({ command: 'npx', status: 'idle', tools: [1, 2, 3], truncated_tools: 0 }),
    'npx · 3 tools'
  );
  assert.equal(
    formatMcpServerMeta({ command: 'uvx', status: 'running', tools: [1, 2], truncated_tools: 4 }),
    'uvx · 2 tools (4 omitted)'
  );
  assert.equal(
    formatMcpServerMeta({ command: 'npx', status: 'connecting', tools: [] }),
    'npx · Connecting...'
  );
  assert.equal(
    formatMcpServerMeta({
      command: 'npx',
      status: 'error',
      tools: [],
      last_error: 'ENOENT:\ncommand not found'
    }),
    'ENOENT: command not found'
  );
});

test('argument splitting and formatting round-trip quoted paths cleanly', () => {
  const args = ['-y', '@modelcontextprotocol/server-filesystem', '/Users/me/My Notes', 'a"b'];
  const formatted = formatArgsText(args);
  assert.equal(formatted, '-y @modelcontextprotocol/server-filesystem "/Users/me/My Notes" "a\\"b"');
  assert.deepEqual(parseArgsText(formatted), args);
  assert.deepEqual(parseArgsText("  --flag 'single quoted'  plain  "), [
    '--flag',
    'single quoted',
    'plain'
  ]);
  assert.deepEqual(parseArgsText(''), []);
});

test('JSON snippet parser extracts mcpServers, single-entry maps, and direct objects', () => {
  const claudeStyle = JSON.stringify({
    mcpServers: {
      filesystem: {
        command: 'npx',
        args: ['-y', '@modelcontextprotocol/server-filesystem', '/tmp'],
        cwd: '~/work',
        env: { API_TOKEN: 'tok_123', DEBUG: '1' }
      }
    }
  });
  assert.deepEqual(parseMcpJsonSnippet(claudeStyle), {
    name: 'filesystem',
    command: 'npx',
    args: ['-y', '@modelcontextprotocol/server-filesystem', '/tmp'],
    cwd: '~/work',
    env: [
      { key: 'API_TOKEN', value: 'tok_123' },
      { key: 'DEBUG', value: '1' }
    ]
  });

  const direct = JSON.stringify({
    name: 'SQLite',
    command: 'uvx',
    args: ['mcp-server-sqlite', '--db-path', '/tmp/a.db']
  });
  assert.deepEqual(parseMcpJsonSnippet(direct), {
    name: 'SQLite',
    command: 'uvx',
    args: ['mcp-server-sqlite', '--db-path', '/tmp/a.db'],
    cwd: '',
    env: []
  });

  const singleKeyMap = JSON.stringify({
    github: { command: 'npx', args: ['-y', '@modelcontextprotocol/server-github'] }
  });
  assert.deepEqual(parseMcpJsonSnippet(singleKeyMap), {
    name: 'github',
    command: 'npx',
    args: ['-y', '@modelcontextprotocol/server-github'],
    cwd: '',
    env: []
  });

  assert.equal(parseMcpJsonSnippet('npx'), null);
  assert.equal(parseMcpJsonSnippet('{not-json}'), null);
  assert.equal(parseMcpJsonSnippet('{"mcpServers":{}}'), null);
});

test('env patch builder omits value for untouched saved secrets and includes replacements', () => {
  const patches = buildMcpEnvPatches([
    { key: 'EXISTING_SECRET', value: '', saved: true, replaced: false },
    { key: 'REPLACED_SECRET', value: 'new-val', saved: true, replaced: true },
    { key: 'NEW_VAR', value: 'abc', saved: false, replaced: true },
    { key: '   ', value: 'ignored', saved: false, replaced: true }
  ]);
  assert.deepEqual(patches, [
    { key: 'EXISTING_SECRET' },
    { key: 'REPLACED_SECRET', value: 'new-val' },
    { key: 'NEW_VAR', value: 'abc' }
  ]);
});
