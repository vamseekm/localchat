// Browser helpers for bounded full-text conversation search via /api/conversations/search.
import { requestJson } from '../shared/api.js';

/**
 * @typedef {{ text: string; matched?: boolean }} SearchTextSpan
 * @typedef {'title' | 'message'} ConversationSearchMatchKind
 * @typedef {{
 *   id: string;
 *   title: string;
 *   weight_id?: string | null;
 *   message_count?: number;
 *   created_at?: number;
 *   updated_at: number;
 * }} SearchConversationSummary
 * @typedef {{
 *   conversation: SearchConversationSummary;
 *   match_kind: ConversationSearchMatchKind;
 *   matched_message_id: number | null;
 *   title_spans: SearchTextSpan[];
 *   snippet: SearchTextSpan[];
 * }} ConversationSearchHit
 * @typedef {{
 *   query: string;
 *   results: ConversationSearchHit[];
 *   truncated: boolean;
 * }} ConversationSearchResponse
 */

export const SEARCH_DEBOUNCE_MS = 150;
export const SEARCH_MAX_QUERY_CHARS = 200;

/**
 * Trim whitespace and cap the query to at most 200 Unicode characters without splitting surrogate pairs.
 * @param {string} raw
 * @returns {string}
 */
export function normalizeSearchQuery(raw) {
  const trimmed = raw.trim();
  if (!trimmed) return '';
  const chars = Array.from(trimmed);
  return chars.length > SEARCH_MAX_QUERY_CHARS
    ? chars.slice(0, SEARCH_MAX_QUERY_CHARS).join('')
    : trimmed;
}

/**
 * Build an encoded same-origin search URL for `/api/conversations/search`.
 * @param {string} query
 * @param {number} [limit]
 * @returns {`/api/conversations/search?${string}`}
 */
export function buildSearchUrl(query, limit) {
  const params = new URLSearchParams();
  params.set('q', query);
  if (typeof limit === 'number') params.set('limit', String(limit));
  return `/api/conversations/search?${params.toString()}`;
}

/**
 * Wrap plain text in a single unmatched span when no highlighted spans are provided.
 * @param {string} text
 * @returns {SearchTextSpan[]}
 */
export function plainSpans(text) {
  return text ? [{ text, matched: false }] : [];
}

/**
 * Return true when a search hit carries a message-body snippet to render below the title.
 * @param {ConversationSearchHit} hit
 * @returns {boolean}
 */
export function hasSnippet(hit) {
  return hit.match_kind === 'message' && Array.isArray(hit.snippet) && hit.snippet.length > 0;
}

/**
 * Query `/api/conversations/search` for ranked title and message matches.
 * @param {string} query
 * @param {{ limit?: number; signal?: AbortSignal }} [options]
 * @returns {Promise<ConversationSearchResponse>}
 */
export async function searchConversations(query, options = {}) {
  const payload = await requestJson(buildSearchUrl(query, options.limit), {
    signal: options.signal
  });
  if (!payload || !Array.isArray(payload.results)) {
    throw new Error('Missing search response.');
  }
  return payload;
}
