// Flat, XSS-free syntax highlighter backed by refractor with 20 curated languages.
// Owns language registration, alias normalization, HAST flattening into merged spans, and exports highlightCode.
import { refractor } from 'refractor/core';
import bash from 'refractor/bash';
import c from 'refractor/c';
import cpp from 'refractor/cpp';
import css from 'refractor/css';
import diff from 'refractor/diff';
import docker from 'refractor/docker';
import go from 'refractor/go';
import java from 'refractor/java';
import javascript from 'refractor/javascript';
import json from 'refractor/json';
import jsx from 'refractor/jsx';
import markdown from 'refractor/markdown';
import markup from 'refractor/markup';
import python from 'refractor/python';
import rust from 'refractor/rust';
import sql from 'refractor/sql';
import toml from 'refractor/toml';
import tsx from 'refractor/tsx';
import typescript from 'refractor/typescript';
import yaml from 'refractor/yaml';

/**
 * @typedef {'comment' | 'keyword' | 'string' | 'literal' | 'fn' | 'punct' | ''} TokenKind
 * @typedef {{ kind: TokenKind; text: string }} HighlightSpan
 * @typedef {{
 *   type: string;
 *   value?: string;
 *   properties?: { className?: unknown };
 *   children?: HastNode[];
 * }} HastNode
 */

for (const grammar of [
  python,
  rust,
  javascript,
  typescript,
  jsx,
  tsx,
  json,
  bash,
  sql,
  markup,
  css,
  c,
  cpp,
  go,
  java,
  yaml,
  toml,
  diff,
  markdown,
  docker
]) {
  refractor.register(grammar);
}

/** @type {Record<string, string>} */
const LANGUAGE_ALIASES = {
  python3: 'python',
  rs: 'rust',
  zsh: 'bash',
  'c++': 'cpp',
  svelte: 'markup',
  jsonc: 'json'
};

const PLAIN_LANGUAGES = new Set(['', 'text', 'txt', 'plain', 'plaintext']);

/** Ordered token groups map overlapping Prism classes (such as macro + property) deterministically.
 * @type {readonly [TokenKind, ReadonlySet<string>][]} */
const TOKEN_GROUPS = [
  ['comment', new Set(['comment', 'prolog', 'doctype', 'cdata'])],
  ['string', new Set(['string', 'char', 'template-string', 'attr-value', 'inserted'])],
  ['keyword', new Set(['keyword', 'control-flow', 'tag', 'boolean', 'important', 'atrule'])],
  ['fn', new Set(['function', 'decorator', 'annotation', 'macro'])],
  ['literal', new Set(['number', 'constant', 'builtin', 'class-name', 'attr-name', 'property', 'symbol', 'deleted'])],
  ['punct', new Set(['punctuation', 'operator'])]
];

/** Resolve a fence language label to a registered refractor language, or empty string for plain text.
 * @param {string} language */
function resolveLanguage(language) {
  const normalized = (language || '').trim().toLowerCase();
  if (PLAIN_LANGUAGES.has(normalized)) return '';
  const mapped = LANGUAGE_ALIASES[normalized] ?? normalized;
  return refractor.registered(mapped) ? mapped : '';
}

/** Derive the display token kind for a HAST element from its Prism class list and parent kind.
 * @param {unknown} className
 * @param {TokenKind} inherited
 * @returns {TokenKind} */
function classifyElement(className, inherited) {
  if (!Array.isArray(className)) return inherited;
  if (className.includes('interpolation')) return '';
  for (const [kind, names] of TOKEN_GROUPS) {
    for (const token of className) {
      if (typeof token === 'string' && names.has(token)) return kind;
    }
  }
  return inherited;
}

/** Append text to the flat span list, coalescing neighboring spans with the same token kind.
 * @param {HighlightSpan[]} spans
 * @param {TokenKind} kind
 * @param {string} text */
function pushSpan(spans, kind, text) {
  if (!text) return;
  const last = spans[spans.length - 1];
  if (last && last.kind === kind) last.text += text;
  else spans.push({ kind, text });
}

/** Walk refractor HAST nodes depth-first and emit merged flat text spans.
 * @param {HastNode[]} nodes
 * @param {TokenKind} inherited
 * @param {HighlightSpan[]} spans */
function flattenNodes(nodes, inherited, spans) {
  for (const node of nodes) {
    if (node.type === 'text' && typeof node.value === 'string') {
      pushSpan(spans, inherited, node.value);
    } else if (node.type === 'element' && Array.isArray(node.children)) {
      const nextKind = classifyElement(node.properties?.className, inherited);
      flattenNodes(node.children, nextKind, spans);
    }
  }
}

/** Highlight source code into flat declarative spans without producing HTML markup.
 * Falls back to one plain span for empty, plain, or unknown languages and on grammar errors.
 * @param {string} code
 * @param {string} language
 * @returns {HighlightSpan[]} */
export function highlightCode(code, language) {
  if (!code) return [];
  const resolved = resolveLanguage(language);
  if (!resolved) return [{ kind: '', text: code }];

  try {
    const root = /** @type {{ children?: HastNode[] }} */ (/** @type {unknown} */ (refractor.highlight(code, resolved)));
    /** @type {HighlightSpan[]} */
    const spans = [];
    if (Array.isArray(root.children)) flattenNodes(root.children, '', spans);
    return spans.length ? spans : [{ kind: '', text: code }];
  } catch {
    return [{ kind: '', text: code }];
  }
}
