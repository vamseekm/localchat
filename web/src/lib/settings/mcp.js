// Pure formatting, argument parsing, JSON-snippet paste, and env patch helpers for local MCP servers.

export const MCP_SERVER_NAME_MAX = 80;

export const mcpTimeoutOptions = /** @type {const} */ ([
  { label: '15s', value: 15 },
  { label: '30s', value: 30 },
  { label: '60s', value: 60 },
  { label: '120s', value: 120 }
]);

/** Sort MCP servers case-insensitively by name, breaking ties by creation time.
 * @template {{ name: string, created_at: number }} T
 * @param {readonly T[]} servers
 * @returns {T[]} */
export function sortMcpServers(servers) {
  return [...servers].sort((a, b) => {
    const byName = a.name.localeCompare(b.name, undefined, { sensitivity: 'base' });
    return byName !== 0 ? byName : a.created_at - b.created_at;
  });
}

/** Format a plain tool count label (`1 tool`, `6 tools`).
 * @param {number} count */
export function formatMcpToolCount(count) {
  const safe = Math.max(0, Math.floor(count));
  return `${safe} ${safe === 1 ? 'tool' : 'tools'}`;
}

/** Format the single-line muted metadata shown on each collapsed Settings MCP server row.
 * @param {{ command: string, status: string, tools: readonly unknown[], truncated_tools?: number, last_error?: string | null }} server */
export function formatMcpServerMeta(server) {
  if (server.status === 'error' && server.last_error?.trim()) {
    return server.last_error.replace(/\s+/g, ' ').trim();
  }
  if (server.status === 'connecting') {
    return `${server.command} · Connecting...`;
  }
  const visible = formatMcpToolCount(server.tools.length);
  const omitted = typeof server.truncated_tools === 'number' && server.truncated_tools > 0
    ? ` (${server.truncated_tools} omitted)`
    : '';
  return `${server.command} · ${visible}${omitted}`;
}

/** Parse a single-line command arguments string into an argv array, supporting single/double
 * quotes and backslash escapes.
 * @param {string} raw
 * @returns {string[]} */
export function parseArgsText(raw) {
  /** @type {string[]} */
  const args = [];
  let current = '';
  let quote = '';
  let hasToken = false;

  for (let i = 0; i < raw.length; i++) {
    const ch = raw[i];
    if (quote) {
      if (ch === '\\' && quote === '"' && i + 1 < raw.length) {
        current += raw[++i];
      } else if (ch === quote) {
        quote = '';
      } else {
        current += ch;
      }
      continue;
    }

    if (/\s/.test(ch)) {
      if (hasToken) {
        args.push(current);
        current = '';
        hasToken = false;
      }
      continue;
    }

    if (ch === '"' || ch === "'") {
      quote = ch;
      hasToken = true;
      continue;
    }

    if (ch === '\\' && i + 1 < raw.length) {
      current += raw[++i];
      hasToken = true;
      continue;
    }

    current += ch;
    hasToken = true;
  }

  if (hasToken) args.push(current);
  return args;
}

/** Format an argv array back into a single editable line, quoting entries with spaces or quotes.
 * @param {readonly string[]} args
 * @returns {string} */
export function formatArgsText(args) {
  return args
    .map(arg => {
      if (arg === '') return '""';
      if (!/[\s"'\\]/.test(arg)) return arg;
      return `"${arg.replace(/\\/g, '\\\\').replace(/"/g, '\\"')}"`;
    })
    .join(' ');
}

/** Convert an object's `env` map into editor rows.
 * @param {unknown} rawEnv
 * @returns {{ key: string, value: string }[]} */
function extractEnvPairs(rawEnv) {
  if (!rawEnv || typeof rawEnv !== 'object' || Array.isArray(rawEnv)) return [];
  /** @type {{ key: string, value: string }[]} */
  const pairs = [];
  for (const [key, val] of Object.entries(rawEnv)) {
    const trimmedKey = key.trim();
    if (!trimmedKey || val === null || val === undefined) continue;
    pairs.push({ key: trimmedKey, value: String(val) });
  }
  return pairs;
}

/** Normalize one server config object into extracted fields if it has a non-empty string `command`.
 * @param {unknown} candidate
 * @param {string} [fallbackName]
 * @returns {{ name: string, command: string, args: string[], cwd: string, env: { key: string, value: string }[] } | null} */
function normalizeServerSnippet(candidate, fallbackName = '') {
  if (!candidate || typeof candidate !== 'object' || Array.isArray(candidate)) return null;
  const obj = /** @type {Record<string, unknown>} */ (candidate);
  if (typeof obj.command !== 'string' || !obj.command.trim()) return null;
  const name = typeof obj.name === 'string' && obj.name.trim() ? obj.name.trim() : fallbackName.trim();
  const args = Array.isArray(obj.args) ? obj.args.map(item => String(item)) : [];
  const cwd = typeof obj.cwd === 'string' ? obj.cwd.trim() : '';
  const env = extractEnvPairs(obj.env);
  return { name, command: obj.command.trim(), args, cwd, env };
}

/** Parse a pasted standard `mcpServers` JSON snippet (or single server JSON object) into form
 * fields. Returns `null` when the text is plain command input rather than MCP JSON.
 * @param {string} raw
 * @returns {{ name: string, command: string, args: string[], cwd: string, env: { key: string, value: string }[] } | null} */
export function parseMcpJsonSnippet(raw) {
  const trimmed = raw.trim();
  if (!trimmed.startsWith('{') || !trimmed.endsWith('}')) return null;
  let parsed;
  try {
    parsed = JSON.parse(trimmed);
  } catch {
    return null;
  }
  if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return null;
  const obj = /** @type {Record<string, unknown>} */ (parsed);

  // Case 1: `{ "mcpServers": { "<name>": { "command": ..., "args": [...] } } }`
  if (obj.mcpServers && typeof obj.mcpServers === 'object' && !Array.isArray(obj.mcpServers)) {
    const entries = Object.entries(/** @type {Record<string, unknown>} */ (obj.mcpServers));
    for (const [key, value] of entries) {
      const normalized = normalizeServerSnippet(value, key);
      if (normalized) return normalized;
    }
    return null;
  }

  // Case 2: Direct `{ "command": ..., "args": [...], "cwd": ..., "env": ... }`
  const direct = normalizeServerSnippet(obj);
  if (direct) return direct;

  // Case 3: Single-entry `{ "<name>": { "command": ..., "args": [...] } }`
  const entries = Object.entries(obj);
  if (entries.length === 1) {
    const [key, value] = entries[0];
    return normalizeServerSnippet(value, key);
  }
  return null;
}

/** Build `McpEnvPatch[]` from editor rows, omitting `value` for untouched saved secrets so the
 * backend preserves them across `PATCH`.
 * @param {readonly { key: string, value: string, saved: boolean, replaced: boolean }[]} rows
 * @returns {{ key: string, value?: string }[]} */
export function buildMcpEnvPatches(rows) {
  /** @type {{ key: string, value?: string }[]} */
  const patches = [];
  for (const row of rows) {
    const key = row.key.trim();
    if (!key) continue;
    if (row.saved && !row.replaced) {
      patches.push({ key });
    } else {
      patches.push({ key, value: row.value });
    }
  }
  return patches;
}
