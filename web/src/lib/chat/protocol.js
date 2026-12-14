// Browser reader for the lchat conversation stream and thinking tags.
const openTag = '<think>';
const closeTag = '</think>';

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

/** Deliver token and optional research events until done. Reject malformed or interrupted replies.
 * @param {Response} response
 * @param {(token: string) => void} append
 * @param {(event: { type: 'status', status: { phase: string, detail: string } } | { type: 'sources', sources: { title: string, url: string, snippet?: string }[] }) => void} [onResearch] */
export async function readReply(response, append, onResearch) {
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
        if (event.type === 'sources' && Array.isArray(event.data)) {
          onResearch?.({ type: 'sources', sources: event.data });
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
