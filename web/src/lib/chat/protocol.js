// Browser reader for the localchat conversation stream, thinking tags, Python runs, and MCP calls.
const openTag = '<think>';
const closeTag = '</think>';
const pythonOpenTag = '<python_run>';
const pythonCloseTag = '</python_run>';
const mcpOpenTag = '<mcp_call>';
const mcpCloseTag = '</mcp_call>';

/**
 * @typedef {import('./sandbox.js').PythonRunRecord} PythonRunRecord
 * @typedef {{
 *   server_name: string;
 *   tool_name: string;
 *   arguments_json: string;
 *   status: 'completed' | 'failed' | 'timed_out' | string;
 *   output: string;
 *   duration_ms: number;
 *   truncated: boolean;
 * }} McpCallRecord
 * @typedef {{
 *   server_name: string;
 *   tool_name: string;
 * }} ToolActivityStatus
 * @typedef {{
 *   prompt_tokens: number;
 *   output_tokens: number;
 *   context_limit: number;
 *   weights_context_limit: number;
 *   omitted_messages: number;
 *   hit_output_limit: boolean;
 * }} ContextUsage
 * @typedef {{ type: 'thinking'; text: string; open: boolean }
 *   | { type: 'python'; record: PythonRunRecord }
 *   | { type: 'mcp'; record: McpCallRecord }
 *   | { type: 'answer'; text: string }} ReplySegment
 */

const tokenFormat = new Intl.NumberFormat('en-US');

/** Format a context usage notice above the composer when usage reaches 75% or messages are omitted.
 * Returns `null` during normal turns below 75% with zero omitted messages.
 * @param {ContextUsage | null | undefined} usage
 * @returns {string | null} */
export function formatContextNotice(usage) {
  if (!usage || usage.context_limit <= 0) return null;
  const used = Math.max(0, usage.prompt_tokens) + Math.max(0, usage.output_tokens);
  const limit = usage.context_limit;
  const omitted = Math.max(0, Math.floor(usage.omitted_messages));
  if (omitted === 0 && used * 4 < limit * 3) return null;
  const counts = `${tokenFormat.format(used)} / ${tokenFormat.format(limit)} tokens`;
  if (omitted === 0) return counts;
  const unit = omitted === 1 ? 'message' : 'messages';
  return `${tokenFormat.format(omitted)} earlier ${unit} omitted · ${counts}`;
}

/** Remove a partial trailing prefix of any known tag while streaming.
 * @param {string} text
 * @param {string[]} tags */
function stripTrailingTagPrefix(text, tags) {
  let maxLen = 0;
  let matchedTag = '';
  for (const tag of tags) {
    const limit = Math.min(text.length, tag.length - 1);
    for (let len = limit; len > maxLen; len--) {
      if (text.endsWith(tag.slice(0, len))) {
        maxLen = len;
        matchedTag = tag;
        break;
      }
    }
  }
  return { kept: maxLen ? text.slice(0, -maxLen) : text, matchedTag };
}

/** Validate and parse one serialized PythonRunRecord JSON payload.
 * @param {string} json
 * @returns {PythonRunRecord | null} */
function parsePythonRecord(json) {
  try {
    const value = JSON.parse(json);
    if (!value || typeof value !== 'object') return null;
    if (typeof value.code !== 'string' || typeof value.status !== 'string') return null;
    return {
      code: value.code,
      status: value.status,
      stdout: typeof value.stdout === 'string' ? value.stdout : '',
      stderr: typeof value.stderr === 'string' ? value.stderr : '',
      result: typeof value.result === 'string' ? value.result : null,
      duration_ms: typeof value.duration_ms === 'number' ? value.duration_ms : 0,
      truncated: Boolean(value.truncated)
    };
  } catch {
    return null;
  }
}

/** Validate and parse one serialized McpCallRecord JSON payload.
 * @param {string} json
 * @returns {McpCallRecord | null} */
function parseMcpRecord(json) {
  try {
    const value = JSON.parse(json);
    if (!value || typeof value !== 'object') return null;
    if (
      typeof value.server_name !== 'string' ||
      typeof value.tool_name !== 'string' ||
      typeof value.status !== 'string'
    ) {
      return null;
    }
    return {
      server_name: value.server_name,
      tool_name: value.tool_name,
      arguments_json: typeof value.arguments_json === 'string' ? value.arguments_json : '{}',
      status: value.status,
      output: typeof value.output === 'string' ? value.output : '',
      duration_ms: typeof value.duration_ms === 'number' ? value.duration_ms : 0,
      truncated: Boolean(value.truncated)
    };
  } catch {
    return null;
  }
}

/** Format a single-line preview for a collapsed `<mcp_call>` disclosure row.
 * @param {McpCallRecord} record
 * @returns {string} */
export function formatMcpPreview(record) {
  const firstLine = record.output
    .split(/\r?\n/)
    .map(line => line.trim())
    .find(Boolean);
  if (firstLine) return firstLine;
  if (record.status === 'timed_out') return 'Timed out';
  if (record.status === 'failed') return 'Failed';
  return '(no output)';
}

/** Pretty-print JSON arguments for an expanded `<mcp_call>` card, falling back to raw text.
 * @param {string} argumentsJson
 * @returns {string} */
export function formatMcpArguments(argumentsJson) {
  const trimmed = argumentsJson.trim();
  if (!trimmed) return '{}';
  try {
    return JSON.stringify(JSON.parse(trimmed), null, 2);
  } catch {
    return trimmed;
  }
}

/** Append visible answer text, merging adjacent answer segments cleanly.
 * @param {ReplySegment[]} segments
 * @param {string} text */
function pushAnswer(segments, text) {
  if (!text.trim()) return;
  const last = segments[segments.length - 1];
  if (last && last.type === 'answer') {
    const prefix = last.text.replace(/[\r\n]+$/, '');
    const suffix = text.replace(/^[\r\n]+/, '');
    last.text = [prefix, suffix].filter(Boolean).join('\n\n');
  } else {
    segments.push({ type: 'answer', text });
  }
}

/** Split an assistant reply into ordered thinking, Python run, MCP call, and Markdown segments.
 * @param {string} raw
 * @returns {{ segments: ReplySegment[]; answerText: string }} */
export function parseReplySegments(raw) {
  /** @type {ReplySegment[]} */
  const segments = [];
  let cursor = 0;

  // Handle prompt-injected thinking where the model emits `</think>` without an opening `<think>`.
  const firstOpen = raw.indexOf(openTag);
  const firstPython = raw.indexOf(pythonOpenTag);
  const firstMcp = raw.indexOf(mcpOpenTag);
  const firstClose = raw.indexOf(closeTag);
  const earliestOpen = Math.min(
    firstOpen < 0 ? Number.POSITIVE_INFINITY : firstOpen,
    firstPython < 0 ? Number.POSITIVE_INFINITY : firstPython,
    firstMcp < 0 ? Number.POSITIVE_INFINITY : firstMcp
  );
  if (firstClose >= 0 && firstClose < earliestOpen) {
    const thought = raw.slice(0, firstClose).trim();
    if (thought) segments.push({ type: 'thinking', text: thought, open: false });
    cursor = firstClose + closeTag.length;
    while (cursor < raw.length && (raw[cursor] === '\r' || raw[cursor] === '\n')) cursor++;
  }

  while (cursor < raw.length) {
    const nextThink = raw.indexOf(openTag, cursor);
    const nextPython = raw.indexOf(pythonOpenTag, cursor);
    const nextMcp = raw.indexOf(mcpOpenTag, cursor);
    const candidates = [
      { kind: 'think', idx: nextThink },
      { kind: 'python', idx: nextPython },
      { kind: 'mcp', idx: nextMcp }
    ].filter(c => c.idx >= 0);

    if (candidates.length === 0) {
      const rest = raw.slice(cursor);
      const { kept, matchedTag } = stripTrailingTagPrefix(rest, [openTag, pythonOpenTag, mcpOpenTag]);
      const cleaned = kept.replace(/^[\r\n]+/, '');
      if (cleaned.trim()) pushAnswer(segments, cleaned);
      if (matchedTag === openTag && !cleaned.trim()) {
        segments.push({ type: 'thinking', text: '', open: true });
      }
      break;
    }

    candidates.sort((a, b) => a.idx - b.idx);
    const picked = candidates[0];
    const tagStart = picked.idx;
    const before = raw.slice(cursor, tagStart).replace(/[\r\n]+$/, '');
    if (before.trim()) pushAnswer(segments, before);

    if (picked.kind === 'think') {
      const bodyStart = tagStart + openTag.length;
      const closeIdx = raw.indexOf(closeTag, bodyStart);
      if (closeIdx < 0) {
        const { kept } = stripTrailingTagPrefix(raw.slice(bodyStart), [closeTag]);
        segments.push({ type: 'thinking', text: kept.trim(), open: true });
        break;
      }
      const thought = raw.slice(bodyStart, closeIdx).trim();
      if (thought) segments.push({ type: 'thinking', text: thought, open: false });
      cursor = closeIdx + closeTag.length;
      while (cursor < raw.length && (raw[cursor] === '\r' || raw[cursor] === '\n')) cursor++;
    } else if (picked.kind === 'python') {
      const bodyStart = tagStart + pythonOpenTag.length;
      const closeIdx = raw.indexOf(pythonCloseTag, bodyStart);
      if (closeIdx < 0) break;
      const record = parsePythonRecord(raw.slice(bodyStart, closeIdx));
      if (record) segments.push({ type: 'python', record });
      cursor = closeIdx + pythonCloseTag.length;
      while (cursor < raw.length && (raw[cursor] === '\r' || raw[cursor] === '\n')) cursor++;
    } else {
      const bodyStart = tagStart + mcpOpenTag.length;
      const closeIdx = raw.indexOf(mcpCloseTag, bodyStart);
      if (closeIdx < 0) break;
      const record = parseMcpRecord(raw.slice(bodyStart, closeIdx));
      if (record) segments.push({ type: 'mcp', record });
      cursor = closeIdx + mcpCloseTag.length;
      while (cursor < raw.length && (raw[cursor] === '\r' || raw[cursor] === '\n')) cursor++;
    }
  }

  const answerText = segments
    .filter(segment => segment.type === 'answer')
    .map(segment => segment.text)
    .join('\n\n');
  return { segments, answerText };
}

/** Separate visible text from a complete or partial thinking block. @param {string} raw */
export function parseReply(raw) {
  const start = raw.indexOf(openTag);
  const inner = start < 0 ? raw : raw.slice(start + openTag.length);
  const end = inner.indexOf(closeTag);
  const before = start < 0 ? '' : raw.slice(0, start);
  if (end >= 0) {
    const prefix = before.replace(/[\r\n]+$/, '');
    const suffix = inner.slice(end + closeTag.length).replace(/^[\r\n]+/, '');
    const answer = [prefix.trim() ? prefix : '', suffix].filter(Boolean).join('\n\n');
    return { thinking: inner.slice(0, end).trim(), answer, open: false };
  }
  if (start >= 0) {
    let keep = inner.length;
    for (let n = closeTag.length - 1; n > 0; n--) {
      if (inner.endsWith(closeTag.slice(0, n))) { keep -= n; break; }
    }
    return { thinking: inner.slice(0, keep).trim(), answer: before.trim(), open: true };
  }
  const open = !!raw.trimStart() && openTag.startsWith(raw.trimStart());
  return { thinking: '', answer: open ? '' : raw, open };
}

/** Deliver token, research, tool-status, and context events until done. Reject malformed or interrupted replies.
 * @param {Response} response
 * @param {(token: string) => void} append
 * @param {(event: { type: 'status', status: { phase: string, detail: string } } | { type: 'sources', sources: { title: string, url: string, snippet?: string }[] }) => void} [onResearch]
 * @param {(usage: ContextUsage) => void} [onContext]
 * @param {(status: ToolActivityStatus) => void} [onToolStatus] */
export async function readReply(response, append, onResearch, onContext, onToolStatus) {
  if (!response.ok) throw new Error(await response.text() || response.statusText);
  if (!response.body) throw new Error('Missing reply stream.');
  const reader = response.body.pipeThrough(new TextDecoderStream()).getReader();
  let buffer = '';
  try {
    while (true) {
      const { value, done } = await reader.read();
      buffer += value ?? '';
      const lines = buffer.split('\n');
      buffer = done ? '' : lines.pop() ?? '';
      for (const line of lines) {
        const data = line.trim().match(/^data:\s*(.+)$/)?.[1]?.trim();
        if (!data) continue;
        const event = JSON.parse(data);
        if (event.type === 'done') return;
        if (event.type === 'error') throw new Error(event.data);
        if (event.type === 'research_status' && event.data && typeof event.data.phase === 'string') {
          onResearch?.({ type: 'status', status: event.data });
          continue;
        }
        if (
          event.type === 'tool_status' &&
          event.data &&
          typeof event.data.server_name === 'string' &&
          typeof event.data.tool_name === 'string'
        ) {
          onToolStatus?.(event.data);
          continue;
        }
        if (event.type === 'sources' && Array.isArray(event.data)) {
          onResearch?.({ type: 'sources', sources: event.data });
          continue;
        }
        if (
          event.type === 'context' &&
          event.data &&
          typeof event.data.prompt_tokens === 'number' &&
          typeof event.data.output_tokens === 'number' &&
          typeof event.data.context_limit === 'number' &&
          typeof event.data.weights_context_limit === 'number' &&
          typeof event.data.omitted_messages === 'number' &&
          typeof event.data.hit_output_limit === 'boolean'
        ) {
          onContext?.(event.data);
          continue;
        }
        if (event.type !== 'token' || typeof event.data !== 'string') throw new Error('Invalid stream event.');
        append(event.data);
      }
      if (done) throw new Error('Reply stream ended early.');
    }
  } finally {
    await reader.cancel().catch(() => {});
    reader.releaseLock();
  }
}
