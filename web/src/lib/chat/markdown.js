// Streaming-safe Markdown and LaTeX math parser returning structured blocks for XSS-free Svelte rendering.
// Owns block/inline tokenization with code-span precedence, currency-safe math rules, and exports parseInline and parseMarkdown.

/**
 * @typedef {{ type: 'text' | 'code' | 'strong' | 'em' | 'strike'; text: string }
 *   | { type: 'link'; text: string; href: string }
 *   | { type: 'math'; tex: string; display: boolean }} InlineRun
 * @typedef {{ type: 'heading'; level: 1 | 2 | 3; runs: InlineRun[] }
 *   | { type: 'paragraph'; runs: InlineRun[] }
 *   | { type: 'code'; language: string; code: string }
 *   | { type: 'math'; tex: string }
 *   | { type: 'list'; ordered: boolean; items: InlineRun[][] }
 *   | { type: 'blockquote'; runs: InlineRun[] }
 *   | { type: 'table'; headers: InlineRun[][]; rows: InlineRun[][][] }
 *   | { type: 'rule' }} Block
 */

const FENCE_RE = /^ {0,3}(`{3,}|~{3,})([^\n]*)$/;
const MATH_OPEN_RE = /^ {0,3}\$\$(.*)$/;
const HEADING_RE = /^ {0,3}(#{1,6})\s+(.+?)\s*#*$/;
const RULE_RE = /^ {0,3}([-*_])(?:\s*\1){2,}\s*$/;
const UL_RE = /^ {0,3}[-*+]\s+(.+)$/;
const OL_RE = /^ {0,3}\d+\.\s+(.+)$/;
const QUOTE_RE = /^ {0,3}>\s?(.*)$/;
const TABLE_SEP_RE = /^\s*\|?(?:\s*:?-{3,}:?\s*\|)+\s*:?-{3,}:?\s*\|?\s*$/;

/** Append plain text to the run list, merging adjacent text nodes.
 * @param {InlineRun[]} runs
 * @param {string} text */
function pushText(runs, text) {
  if (!text) return;
  const last = runs[runs.length - 1];
  if (last && last.type === 'text') last.text += text;
  else runs.push({ type: 'text', text });
}

/** Check whether the character at `index` is preceded by an odd number of backslashes.
 * @param {string} source
 * @param {number} index */
function isEscaped(source, index) {
  let backslashes = 0;
  for (let i = index - 1; i >= 0 && source[i] === '\\'; i--) backslashes++;
  return backslashes % 2 === 1;
}

/** Find the first unescaped occurrence of `token` in `source` within `[start, limit)`.
 * @param {string} source
 * @param {string} token
 * @param {number} start
 * @param {number} [limit] */
function findUnescaped(source, token, start, limit = source.length) {
  let pos = source.indexOf(token, start);
  while (pos >= 0 && pos + token.length <= limit) {
    if (!isEscaped(source, pos)) return pos;
    pos = source.indexOf(token, pos + 1);
  }
  return -1;
}

/** Match a complete single-line or multi-line `$$...$$` display math block at `index`.
 * Returns `null` for empty delimiters, lines with trailing text, or unclosed streaming blocks.
 * @param {string[]} lines
 * @param {number} index
 * @returns {{ tex: string; nextIndex: number } | null} */
function matchMathBlock(lines, index) {
  const open = lines[index].match(MATH_OPEN_RE);
  if (!open) return null;

  // Single-line display math requires only whitespace after the first unescaped closing `$$`.
  const rest = open[1];
  const sameLineClose = findUnescaped(rest, '$$', 0);
  if (sameLineClose >= 0) {
    if (rest.slice(sameLineClose + 2).trim() !== '') return null;
    const tex = rest.slice(0, sameLineClose).trim();
    return tex ? { tex, nextIndex: index + 1 } : null;
  }

  // Multi-line display math scans forward until a closing `$$` line, stopping before code fences.
  const body = [];
  if (rest.trim()) body.push(rest);
  for (let j = index + 1; j < lines.length; j++) {
    if (FENCE_RE.test(lines[j])) return null;
    const close = findUnescaped(lines[j], '$$', 0);
    if (close >= 0 && lines[j].slice(close + 2).trim() === '') {
      const beforeClose = lines[j].slice(0, close);
      if (beforeClose.trim()) body.push(beforeClose);
      const tex = body.join('\n').trim();
      return tex ? { tex, nextIndex: j + 1 } : null;
    }
    body.push(lines[j]);
  }
  return null;
}

/** Split one Markdown table row into trimmed cell strings.
 * @param {string} line */
function splitTableRow(line) {
  const trimmed = line.trim().replace(/^\|/, '').replace(/\|$/, '');
  return trimmed.split(/(?<!\\)\|/).map(cell => cell.replace(/\\\|/g, '|').trim());
}

/** Check whether a line opens a block element that terminates a paragraph.
 * @param {string[]} lines
 * @param {number} index */
function startsBlock(lines, index) {
  const line = lines[index];
  if (!line.trim()) return true;
  if (FENCE_RE.test(line) || HEADING_RE.test(line) || RULE_RE.test(line)) return true;
  if (UL_RE.test(line) || OL_RE.test(line) || QUOTE_RE.test(line)) return true;
  if (matchMathBlock(lines, index) !== null) return true;
  return index + 1 < lines.length && line.includes('|') && TABLE_SEP_RE.test(lines[index + 1]);
}

/** Parse inline code, currency-safe LaTeX math, emphasis, strikethrough, and safe HTTP(S) links.
 * Unclosed markers stay plain text so partial streaming tokens remain readable.
 * @param {string} source
 * @returns {InlineRun[]} */
export function parseInline(source) {
  /** @type {InlineRun[]} */
  const runs = [];
  let i = 0;

  while (i < source.length) {
    // Inline code spans have highest precedence and protect inner `$` and emphasis punctuation.
    if (source[i] === '`') {
      const end = source.indexOf('`', i + 1);
      if (end > i + 1) {
        runs.push({ type: 'code', text: source.slice(i + 1, end) });
        i = end + 1;
        continue;
      }
    }

    // Escaped `\$` emits a literal dollar sign and never opens or closes math.
    if (source[i] === '\\' && source[i + 1] === '$') {
      pushText(runs, '$');
      i += 2;
      continue;
    }

    // Inline display math `$$...$$` runs before single `$...$` and never falls through when unclosed.
    if (source[i] === '$' && source[i + 1] === '$') {
      const end = findUnescaped(source, '$$', i + 2);
      if (end > i + 2) {
        const tex = source.slice(i + 2, end).trim();
        if (tex) {
          runs.push({ type: 'math', tex, display: true });
          i = end + 2;
          continue;
        }
      }
      pushText(runs, '$$');
      i += 2;
      continue;
    }

    // Single-line inline math `$...$` rejects whitespace boundaries and currency/digit follow-ups.
    if (source[i] === '$' && i + 1 < source.length && !/\s/.test(source[i + 1])) {
      const lineEnd = source.indexOf('\n', i + 1);
      const limit = lineEnd >= 0 ? lineEnd : source.length;
      const end = findUnescaped(source, '$', i + 1, limit);
      if (
        end > i + 1
        && !/\s/.test(source[end - 1])
        && !/[\d$]/.test(source[end + 1] ?? '')
      ) {
        runs.push({ type: 'math', tex: source.slice(i + 1, end), display: false });
        i = end + 1;
        continue;
      }
    }

    // Only allow explicit http/https links; keep other protocols as literal text.
    if (source[i] === '[') {
      const closeLabel = source.indexOf(']', i + 1);
      if (closeLabel > i + 1 && source[closeLabel + 1] === '(') {
        const closeHref = source.indexOf(')', closeLabel + 2);
        if (closeHref > closeLabel + 2) {
          const href = source.slice(closeLabel + 2, closeHref).trim();
          if (/^https?:\/\/\S+$/i.test(href)) {
            runs.push({ type: 'link', text: source.slice(i + 1, closeLabel), href });
            i = closeHref + 1;
            continue;
          }
        }
      }
    }

    // Two-character delimiters (**strong**, ~~strike~~) match before single-char emphasis.
    const pair = source.slice(i, i + 2);
    if (pair === '**' || pair === '~~') {
      const end = source.indexOf(pair, i + 2);
      if (end > i + 2) {
        runs.push({ type: pair === '**' ? 'strong' : 'strike', text: source.slice(i + 2, end) });
        i = end + 2;
        continue;
      }
    }

    if (source[i] === '*' && source[i + 1] !== '*' && source[i + 1] !== ' ') {
      const end = source.indexOf('*', i + 1);
      if (end > i + 1 && source[end - 1] !== ' ') {
        runs.push({ type: 'em', text: source.slice(i + 1, end) });
        i = end + 1;
        continue;
      }
    }

    pushText(runs, source[i]);
    i++;
  }

  return runs;
}

/** Parse a complete or partially streamed Markdown reply into structured blocks.
 * @param {string} source
 * @returns {Block[]} */
export function parseMarkdown(source) {
  if (!source) return [];
  const lines = source.replace(/\r\n?/g, '\n').split('\n');
  /** @type {Block[]} */
  const blocks = [];
  let i = 0;

  while (i < lines.length) {
    const line = lines[i];
    if (!line.trim()) {
      i++;
      continue;
    }

    // Fenced code blocks consume lines verbatim until a closing fence or end of stream.
    const fence = line.match(FENCE_RE);
    if (fence) {
      const marker = fence[1];
      const language = fence[2].trim().split(/\s+/)[0] ?? '';
      const closeRe = new RegExp(`^ {0,3}${marker[0]}{${marker.length},}\\s*$`);
      const body = [];
      i++;
      while (i < lines.length && !closeRe.test(lines[i])) {
        body.push(lines[i]);
        i++;
      }
      if (i < lines.length) i++;
      blocks.push({ type: 'code', language, code: body.join('\n') });
      continue;
    }

    // Closed display math blocks run after code fences so `$$` inside fences stays code.
    const mathBlock = matchMathBlock(lines, i);
    if (mathBlock) {
      blocks.push({ type: 'math', tex: mathBlock.tex });
      i = mathBlock.nextIndex;
      continue;
    }

    const heading = line.match(HEADING_RE);
    if (heading) {
      const level = /** @type {1 | 2 | 3} */ (Math.min(3, heading[1].length));
      blocks.push({ type: 'heading', level, runs: parseInline(heading[2]) });
      i++;
      continue;
    }

    if (RULE_RE.test(line)) {
      blocks.push({ type: 'rule' });
      i++;
      continue;
    }

    // Pipe tables require a valid separator row immediately beneath the header line.
    if (i + 1 < lines.length && line.includes('|') && TABLE_SEP_RE.test(lines[i + 1])) {
      const headers = splitTableRow(line).map(parseInline);
      i += 2;
      const rows = [];
      while (i < lines.length && lines[i].trim() && lines[i].includes('|')) {
        const cells = splitTableRow(lines[i]).map(parseInline);
        while (cells.length < headers.length) cells.push([]);
        rows.push(cells.slice(0, headers.length));
        i++;
      }
      blocks.push({ type: 'table', headers, rows });
      continue;
    }

    if (QUOTE_RE.test(line)) {
      const quote = [];
      while (i < lines.length && QUOTE_RE.test(lines[i])) {
        quote.push(lines[i].replace(QUOTE_RE, '$1'));
        i++;
      }
      blocks.push({ type: 'blockquote', runs: parseInline(quote.join('\n')) });
      continue;
    }

    if (UL_RE.test(line) || OL_RE.test(line)) {
      const ordered = OL_RE.test(line);
      const pattern = ordered ? OL_RE : UL_RE;
      const items = [];
      while (i < lines.length) {
        const match = lines[i].match(pattern);
        if (!match) break;
        items.push(parseInline(match[1]));
        i++;
      }
      blocks.push({ type: 'list', ordered, items });
      continue;
    }

    // Group contiguous plain lines into one paragraph block.
    const para = [line];
    i++;
    while (i < lines.length && !startsBlock(lines, i)) {
      para.push(lines[i]);
      i++;
    }
    blocks.push({ type: 'paragraph', runs: parseInline(para.join('\n')) });
  }

  return blocks;
}
