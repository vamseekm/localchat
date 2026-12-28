// Browser helpers for fetching, copying, downloading, and printing exported conversations.
import { HttpError } from '../shared/api.js';

/**
 * @typedef {'markdown' | 'pdf' | 'html'} ExportTab
 * @typedef {{
 *   tab: ExportTab;
 *   text: string;
 *   filename: string;
 *   slug: string;
 *   contentType: string;
 * }} ExportPayload
 */

const EXTENSION_RE = /\.(?:md|markdown|html|htm|pdf)$/i;

/** Strip directory separators, leading dots, and control characters from a parsed filename.
 * @param {string} raw
 * @returns {string} */
function sanitizeParsedFilename(raw) {
  const leaf = raw
    .replaceAll('\\', '/')
    .split('/')
    .pop() ?? '';
  let cleaned = '';
  for (const ch of leaf) {
    const code = ch.charCodeAt(0);
    if (code >= 0x20 && code !== 0x7f) cleaned += ch;
  }
  return cleaned.trim().replace(/^\.+/, '');
}

/** Parse a safe download filename from an HTTP `Content-Disposition` header, preferring RFC 5987
 * `filename*=UTF-8''...` and falling back to quoted `filename="..."` or `fallback`.
 * @param {string | null | undefined} header
 * @param {string} fallback
 * @returns {string} */
export function parseContentDispositionFilename(header, fallback) {
  if (!header) return fallback;

  // Prefer RFC 5987 UTF-8 filename* when present and validly percent-encoded.
  const starMatch = header.match(/filename\*\s*=\s*(?:UTF-8|utf-8)'[^']*'([^;\r\n]+)/i);
  if (starMatch) {
    try {
      const decoded = sanitizeParsedFilename(decodeURIComponent(starMatch[1].trim()));
      if (decoded) return decoded;
    } catch {
      // Malformed percent-encoding falls back to ASCII filename or fallback.
    }
  }

  // Fallback to standard quoted or token `filename=...` parameter.
  const quotedMatch = header.match(/(?:^|;)\s*filename\s*=\s*"((?:\\.|[^"\\])*)"/i);
  if (quotedMatch) {
    const unescaped = quotedMatch[1].replace(/\\(.)/g, '$1');
    const cleaned = sanitizeParsedFilename(unescaped);
    if (cleaned) return cleaned;
  }

  const plainMatch = header.match(/(?:^|;)\s*filename\s*=\s*([^;\r\n]+)/i);
  if (plainMatch) {
    const cleaned = sanitizeParsedFilename(plainMatch[1].trim());
    if (cleaned) return cleaned;
  }

  return fallback;
}

/** Return the filename without its export extension, falling back to `"conversation"`.
 * @param {string} filename
 * @returns {string} */
export function filenameStem(filename) {
  const stem = filename.trim().replace(EXTENSION_RE, '');
  return stem || 'conversation';
}

/** Derive the `.pdf` filename corresponding to a backend HTML export filename.
 * @param {string} htmlFilename
 * @returns {string} */
export function derivePdfFilename(htmlFilename) {
  return `${filenameStem(htmlFilename)}.pdf`;
}

/** Format a Unix timestamp in milliseconds as deterministic UTC `YYYY-MM-DD HH:MM UTC` matching
 * the Rust backend exporter.
 * @param {number} unixMs
 * @returns {string} */
export function formatUtcTimestamp(unixMs) {
  const safeMs = Number.isFinite(unixMs) ? unixMs : 0;
  const date = new Date(safeMs);
  const pad = (/** @type {number} */ n) => String(n).padStart(2, '0');
  const year = String(date.getUTCFullYear()).padStart(4, '0');
  const month = pad(date.getUTCMonth() + 1);
  const day = pad(date.getUTCDate());
  const hour = pad(date.getUTCHours());
  const minute = pad(date.getUTCMinutes());
  return `${year}-${month}-${day} ${hour}:${minute} UTC`;
}

/** Fetch an exported conversation document from `GET /api/conversations/{id}/export`.
 * @param {string} conversationId
 * @param {ExportTab} tab
 * @param {{ signal?: AbortSignal }} [options]
 * @returns {Promise<ExportPayload>} */
export async function exportConversation(conversationId, tab, options = {}) {
  const query =
    tab === 'markdown'
      ? 'format=markdown'
      : tab === 'pdf'
        ? 'format=html&mode=print'
        : 'format=html';
  const url = `/api/conversations/${encodeURIComponent(conversationId)}/export?${query}`;
  const response = await fetch(url, { signal: options.signal });
  if (!response.ok) {
    const message = (await response.text()).trim() || response.statusText || `HTTP ${response.status}`;
    throw new HttpError(response.status, message);
  }

  const text = await response.text();
  const fallback = tab === 'markdown' ? 'conversation.md' : 'conversation.html';
  const rawName = parseContentDispositionFilename(response.headers.get('Content-Disposition'), fallback);
  const filename = tab === 'pdf' ? derivePdfFilename(rawName) : rawName;
  const slug = filenameStem(filename);
  const contentType =
    response.headers.get('Content-Type') ||
    (tab === 'markdown' ? 'text/markdown; charset=utf-8' : 'text/html; charset=utf-8');

  return { tab, text, filename, slug, contentType };
}

/** Copy exported Markdown as plain text or HTML as rich `text/html` with a plain-text fallback.
 * @param {string} text
 * @param {'markdown' | 'html'} format
 * @returns {Promise<boolean>} */
export async function copyExport(text, format) {
  if (!text || typeof navigator === 'undefined' || !navigator.clipboard) return false;

  if (
    format === 'html' &&
    typeof ClipboardItem !== 'undefined' &&
    typeof navigator.clipboard.write === 'function'
  ) {
    try {
      const item = new ClipboardItem({
        'text/html': new Blob([text], { type: 'text/html' }),
        'text/plain': new Blob([text], { type: 'text/plain' })
      });
      await navigator.clipboard.write([item]);
      return true;
    } catch {
      // Fall back to plain-text clipboard write when rich ClipboardItem is blocked.
    }
  }

  if (typeof navigator.clipboard.writeText !== 'function') return false;
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return false;
  }
}

/** Trigger a client-side file download from an already-fetched export payload.
 * @param {string} text
 * @param {string} filename
 * @param {string} mimeType */
export function downloadExport(text, filename, mimeType) {
  if (typeof document === 'undefined' || typeof URL === 'undefined') return;
  const blob = new Blob([text], { type: mimeType });
  const objectUrl = URL.createObjectURL(blob);
  const anchor = document.createElement('a');
  anchor.href = objectUrl;
  anchor.download = filename;
  anchor.style.display = 'none';
  document.body.appendChild(anchor);
  anchor.click();
  anchor.remove();
  setTimeout(() => URL.revokeObjectURL(objectUrl), 0);
}

/** Print a print-ready standalone HTML document via an isolated hidden iframe (scripts disabled)
 * so the browser Save as PDF dialog defaults to `<slug>.pdf` and cleans up after printing.
 * @param {string} html
 * @param {string} slug
 * @returns {() => void} cleanup handle */
export function printHtmlDocument(html, slug) {
  if (typeof document === 'undefined') return () => {};
  const iframe = document.createElement('iframe');
  iframe.setAttribute('aria-hidden', 'true');
  iframe.setAttribute('data-export-print-frame', 'true');
  iframe.tabIndex = -1;
  iframe.style.position = 'fixed';
  iframe.style.right = '0';
  iframe.style.bottom = '0';
  iframe.style.width = '0';
  iframe.style.height = '0';
  iframe.style.border = '0';
  iframe.style.visibility = 'hidden';

  const originalTitle = document.title;
  const printTitle = slug || 'conversation';
  let cleaned = false;
  /** @type {ReturnType<typeof setTimeout> | undefined} */
  let fallbackTimer;

  const cleanup = () => {
    if (cleaned) return;
    cleaned = true;
    clearTimeout(fallbackTimer);
    window.removeEventListener('afterprint', cleanup);
    try {
      iframe.contentWindow?.removeEventListener('afterprint', cleanup);
    } catch {
      // Ignore detach errors if iframe was already removed.
    }
    if (document.title === printTitle) {
      document.title = originalTitle;
    }
    iframe.remove();
  };

  const triggerPrint = () => {
    if (cleaned || !iframe.isConnected) return;
    const win = iframe.contentWindow;
    const doc = iframe.contentDocument;
    if (!win || !doc) {
      cleanup();
      return;
    }
    try {
      doc.title = printTitle;
      document.title = printTitle;
      win.addEventListener('afterprint', cleanup, { once: true });
      window.addEventListener('afterprint', cleanup, { once: true });
      fallbackTimer = setTimeout(cleanup, 60_000);
      win.focus();
      win.print();
    } catch {
      cleanup();
    }
  };

  iframe.addEventListener('load', triggerPrint, { once: true });
  iframe.setAttribute('sandbox', 'allow-modals allow-same-origin');
  iframe.srcdoc = html;
  document.body.appendChild(iframe);
  return cleanup;
}
