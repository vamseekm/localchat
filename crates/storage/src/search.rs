//! SQLite FTS5 full-text conversation search, index sanitization, and snippet windowing.

use std::collections::{HashMap, HashSet};

use diesel::prelude::*;
use diesel::sql_types::{BigInt, Nullable, Text};
use diesel::sqlite::SqliteConnection;
use diesel_async::RunQueryDsl;
use garde::Validate;
use protocol::{
    CONVERSATION_SEARCH_DEFAULT_LIMIT, ConversationSearchHit, ConversationSearchMatchKind,
    ConversationSearchResponse, ConversationSummary, MCP_CALL_CLOSE_TAG, MCP_CALL_OPEN_TAG,
    McpCallRecord, PYTHON_RUN_CLOSE_TAG, PYTHON_RUN_OPEN_TAG, ParsedMessage, PythonRunRecord, Role,
    SearchConversationsQuery, SearchTextSpan, THINK_CLOSE_TAG, THINK_OPEN_TAG,
};

use crate::{
    db::AsyncSqliteConn, error::StorageError, models::NewSearchDocRow, schema::search_docs,
    store::Storage,
};

const MAX_SEARCH_TERMS: usize = 8;
const SNIPPET_LEADING_CHARS: usize = 24;
const SNIPPET_MAX_CHARS: usize = 100;
const HIGHLIGHT_OPEN: char = '\x02';
const HIGHLIGHT_CLOSE: char = '\x03';
const ELLIPSIS: &str = "…";

/// Raw SQL projection for ranked conversation matches from `search_fts` + `conversations`.
#[derive(Debug, QueryableByName)]
struct RankedConversationRow {
    #[diesel(sql_type = Text)]
    id: String,
    #[diesel(sql_type = Text)]
    title: String,
    #[diesel(sql_type = Nullable<Text>)]
    weight_id: Option<String>,
    #[diesel(sql_type = BigInt)]
    message_count: i64,
    #[diesel(sql_type = BigInt)]
    created_at: i64,
    #[diesel(sql_type = BigInt)]
    updated_at: i64,
}

/// Raw SQL projection for conversation ID sets returned by title match checks.
#[derive(Debug, QueryableByName)]
struct ConversationIdRow {
    #[diesel(sql_type = Text)]
    conversation_id: String,
}

/// Raw SQL projection for highlighted titles returned by FTS5 `highlight()`.
#[derive(Debug, QueryableByName)]
struct TitleHighlightRow {
    #[diesel(sql_type = Text)]
    conversation_id: String,
    #[diesel(sql_type = Text)]
    highlighted_title: String,
}

/// Raw SQL projection for ranked message snippets returned by FTS5 `snippet()`.
#[derive(Debug, QueryableByName)]
struct MessageSnippetRow {
    #[diesel(sql_type = Text)]
    conversation_id: String,
    #[diesel(sql_type = BigInt)]
    message_id: i64,
    #[diesel(sql_type = Text)]
    highlighted_snippet: String,
}

/// Raw SQL projection for legacy `search_docs` rows awaiting startup sanitization.
#[derive(Debug, QueryableByName)]
struct LegacySearchDocRow {
    #[diesel(sql_type = BigInt)]
    id: i64,
    #[diesel(sql_type = Text)]
    body: String,
}

/// Inserts a sanitized message entry into `search_docs` inside the caller's active transaction so
/// `search_fts` stays transactionally synchronized with `messages`.
///
/// # Errors
/// Returns [`StorageError::Internal`] if inserting the `search_docs` row fails.
pub(crate) async fn index_message_search_doc(
    tx: &mut AsyncSqliteConn,
    conversation_id: &str,
    message_id: i64,
    role: Role,
    raw_content: &str,
) -> Result<(), StorageError> {
    let cleaned = sanitize_message_for_search(role, raw_content);
    if cleaned.is_empty() {
        return Ok(());
    }
    let row = NewSearchDocRow {
        conversation_id,
        message_id: Some(message_id),
        title: "",
        body: &cleaned,
    };
    diesel::insert_into(search_docs::table)
        .values(&row)
        .execute(tx)
        .await
        .map_err(StorageError::db_err("failed to index message search doc"))?;
    Ok(())
}

/// Runs a fast idempotent startup cleanup pass over upgraded `search_docs` rows whose assistant
/// bodies still contain legacy `<think>`, `<python_run>`, or `<mcp_call>` transport markup.
///
/// # Errors
/// Returns [`StorageError::Internal`] if reading or updating legacy `search_docs` rows fails.
pub(crate) fn sanitize_legacy_search_docs(conn: &mut SqliteConnection) -> Result<(), StorageError> {
    let legacy_rows: Vec<LegacySearchDocRow> = diesel::RunQueryDsl::load(
        diesel::sql_query(
            "SELECT sd.id, sd.body
             FROM search_docs sd
             INNER JOIN messages m ON m.id = sd.message_id
             WHERE sd.message_id IS NOT NULL
               AND m.role = 'assistant'
               AND (
                   sd.body LIKE '%<think>%'
                   OR sd.body LIKE '%</think>%'
                   OR sd.body LIKE '%<python_run>%'
                   OR sd.body LIKE '%<mcp_call>%'
               )",
        ),
        conn,
    )
    .map_err(StorageError::db_err("failed to scan legacy search docs"))?;

    for row in legacy_rows {
        let cleaned = sanitize_message_for_search(Role::Assistant, &row.body);
        if cleaned != row.body {
            diesel::RunQueryDsl::execute(
                diesel::update(search_docs::table.filter(search_docs::id.eq(row.id)))
                    .set(search_docs::body.eq(&cleaned)),
                conn,
            )
            .map_err(StorageError::db_err("failed to sanitize legacy search doc"))?;
        }
    }
    Ok(())
}

impl Storage {
    /// Executes a bounded SQLite FTS5 full-text search across active conversation titles and
    /// message contents, ranking single-row co-occurrence hits first, weighting titles 4x above
    /// message bodies via BM25, and tie-breaking by `conversations.updated_at DESC`.
    ///
    /// # Errors
    /// Returns [`StorageError::InvalidInput`] if `query` fails `garde` validation, or
    /// [`StorageError::Internal`] if querying SQLite fails.
    pub async fn search_conversations(
        &self,
        query: &SearchConversationsQuery,
    ) -> Result<ConversationSearchResponse, StorageError> {
        // Validate inbound query bounds and build safe FTS5 phrase-prefix terms.
        query
            .validate()
            .map_err(|report| StorageError::InvalidInput(report.to_string()))?;
        let trimmed_query = query.q.trim().to_string();
        let limit = query.limit.unwrap_or(CONVERSATION_SEARCH_DEFAULT_LIMIT);
        let terms = build_fts_terms(&trimmed_query);
        if terms.is_empty() {
            return Ok(ConversationSearchResponse {
                query: trimmed_query,
                results: Vec::new(),
                truncated: false,
            });
        }

        let all_terms_expr = terms.join(" ");
        let any_terms_expr = terms.join(" OR ");
        let fetch_limit = i64::try_from(limit.saturating_add(1)).unwrap_or(i64::MAX);

        // Execute ranking, title highlighting, and best-message snippet queries under one lock.
        let mut conn = self.conn.lock().await;
        let mut ranked = load_ranked_conversations(
            &mut conn,
            &terms,
            &all_terms_expr,
            &any_terms_expr,
            fetch_limit,
        )
        .await?;
        let truncated = ranked.len() > limit;
        if truncated {
            ranked.truncate(limit);
        }
        if ranked.is_empty() {
            return Ok(ConversationSearchResponse {
                query: trimmed_query,
                results: Vec::new(),
                truncated: false,
            });
        }

        let conv_ids: Vec<&str> = ranked.iter().map(|row| row.id.as_str()).collect();
        let title_all_matched =
            load_title_all_matched(&mut conn, &conv_ids, &all_terms_expr).await?;
        let title_highlights = load_title_highlights(&mut conn, &conv_ids, &any_terms_expr).await?;

        // Fetch best matching message snippets only for hits not fully satisfied by their title.
        let need_snippet_ids: Vec<&str> = conv_ids
            .iter()
            .copied()
            .filter(|conv_id| !title_all_matched.contains(*conv_id))
            .collect();
        let mut message_snippets = if need_snippet_ids.is_empty() {
            HashMap::new()
        } else {
            load_best_message_snippets(&mut conn, &need_snippet_ids, &all_terms_expr).await?
        };

        // For cross-row hits where no single message contained all terms, prefer a message
        // matching terms absent from the title so the user sees why the thread matched.
        let remaining_ids: Vec<&str> = need_snippet_ids
            .iter()
            .copied()
            .filter(|conv_id| !message_snippets.contains_key(*conv_id))
            .collect();
        if !remaining_ids.is_empty() {
            let mut no_title_match_ids = Vec::new();
            let mut partial_title_ids = Vec::new();
            for conv_id in remaining_ids {
                if title_highlights.contains_key(conv_id) {
                    partial_title_ids.push(conv_id);
                } else {
                    no_title_match_ids.push(conv_id);
                }
            }
            if !no_title_match_ids.is_empty() {
                message_snippets.extend(
                    load_best_message_snippets(&mut conn, &no_title_match_ids, &any_terms_expr)
                        .await?,
                );
            }
            for conv_id in partial_title_ids {
                let cross_expr = select_cross_row_message_expr(&mut conn, conv_id, &terms).await?;
                let expr = cross_expr.as_deref().unwrap_or(any_terms_expr.as_str());
                if let Some(hit) = load_best_message_snippets(&mut conn, &[conv_id], expr)
                    .await?
                    .remove(conv_id)
                {
                    message_snippets.insert(conv_id.to_string(), hit);
                }
            }
        }

        // Assemble final wire hits with clean spans and tightly windowed message snippets.
        let results = ranked
            .into_iter()
            .map(|row| {
                let clean_title = strip_sentinels(&row.title);
                let title_spans = title_highlights
                    .get(&row.id)
                    .map(|marked| parse_marked_spans(marked))
                    .filter(|spans| !spans.is_empty())
                    .unwrap_or_else(|| {
                        vec![SearchTextSpan {
                            text: clean_title,
                            matched: false,
                        }]
                    });
                let (match_kind, matched_message_id, snippet) = if title_all_matched
                    .contains(&row.id)
                {
                    (ConversationSearchMatchKind::Title, None, Vec::new())
                } else if let Some((msg_id, marked_snippet)) = message_snippets.remove(&row.id) {
                    let windowed = window_snippet_spans(parse_marked_spans(&marked_snippet));
                    (ConversationSearchMatchKind::Message, Some(msg_id), windowed)
                } else {
                    (ConversationSearchMatchKind::Title, None, Vec::new())
                };
                ConversationSearchHit {
                    conversation: ConversationSummary {
                        id: row.id,
                        title: row.title,
                        weight_id: row.weight_id,
                        message_count: u64::try_from(row.message_count).unwrap_or(0),
                        created_at: row.created_at,
                        updated_at: row.updated_at,
                    },
                    match_kind,
                    matched_message_id,
                    title_spans,
                    snippet,
                }
            })
            .collect();

        Ok(ConversationSearchResponse {
            query: trimmed_query,
            results,
            truncated,
        })
    }
}

/// Runs the primary ranked search query combining cross-row `INTERSECT` term matching with
/// single-row co-occurrence priority, 4x title BM25 weighting, and `updated_at DESC` tie-breaks.
///
/// # Errors
/// Returns [`StorageError::Internal`] if querying SQLite fails.
async fn load_ranked_conversations(
    conn: &mut AsyncSqliteConn,
    terms: &[String],
    all_terms_expr: &str,
    any_terms_expr: &str,
    fetch_limit: i64,
) -> Result<Vec<RankedConversationRow>, StorageError> {
    // Single-term queries scan search_fts once and aggregate best BM25 score directly.
    if terms.len() == 1 {
        let sql = "WITH scored_hits AS MATERIALIZED (
                 SELECT sd.conversation_id, bm25(search_fts, 4.0, 1.0) AS score
                 FROM search_fts
                 INNER JOIN search_docs sd ON sd.id = search_fts.rowid
                 INNER JOIN conversations c ON c.id = sd.conversation_id
                 LEFT JOIN messages m ON m.id = sd.message_id
                 WHERE search_fts MATCH ?
                   AND c.deleted_at IS NULL
                   AND (sd.message_id IS NULL OR m.deleted_at IS NULL)
             ),
             best_scores AS (
                 SELECT conversation_id, MIN(score) AS best_score
                 FROM scored_hits
                 GROUP BY conversation_id
             )
             SELECT
                 c.id,
                 c.title,
                 c.weight_id,
                 (SELECT COUNT(*) FROM messages m
                  WHERE m.conversation_id = c.id AND m.deleted_at IS NULL) AS message_count,
                 c.created_at,
                 c.updated_at
             FROM best_scores b
             INNER JOIN conversations c ON c.id = b.conversation_id
             WHERE c.deleted_at IS NULL
             ORDER BY
                 b.best_score ASC,
                 c.updated_at DESC,
                 c.id ASC
             LIMIT ?";
        return diesel::sql_query(sql)
            .into_boxed()
            .bind::<Text, _>(all_terms_expr)
            .bind::<BigInt, _>(fetch_limit)
            .load::<RankedConversationRow>(conn)
            .await
            .map_err(StorageError::db_err("failed to search conversations"));
    }

    let intersect_branches = vec![
        "SELECT DISTINCT sd.conversation_id
         FROM search_fts
         INNER JOIN search_docs sd ON sd.id = search_fts.rowid
         INNER JOIN conversations c ON c.id = sd.conversation_id
         LEFT JOIN messages m ON m.id = sd.message_id
         WHERE search_fts MATCH ?
           AND c.deleted_at IS NULL
           AND (sd.message_id IS NULL OR m.deleted_at IS NULL)";
        terms.len()
    ]
    .join(" INTERSECT ");

    let sql = format!(
        "WITH matched_convs AS MATERIALIZED (
             {intersect_branches}
         ),
         co_hits AS MATERIALIZED (
             SELECT sd.conversation_id, bm25(search_fts, 4.0, 1.0) AS score
             FROM search_fts
             INNER JOIN search_docs sd ON sd.id = search_fts.rowid
             INNER JOIN matched_convs mc ON mc.conversation_id = sd.conversation_id
             LEFT JOIN messages m ON m.id = sd.message_id
             WHERE search_fts MATCH ?
               AND (sd.message_id IS NULL OR m.deleted_at IS NULL)
         ),
         co_occur AS (
             SELECT conversation_id, MIN(score) AS co_score
             FROM co_hits
             GROUP BY conversation_id
         ),
         any_hits AS MATERIALIZED (
             SELECT sd.conversation_id, bm25(search_fts, 4.0, 1.0) AS score
             FROM search_fts
             INNER JOIN search_docs sd ON sd.id = search_fts.rowid
             INNER JOIN matched_convs mc ON mc.conversation_id = sd.conversation_id
             LEFT JOIN messages m ON m.id = sd.message_id
             WHERE search_fts MATCH ?
               AND (sd.message_id IS NULL OR m.deleted_at IS NULL)
         ),
         any_scores AS (
             SELECT conversation_id, MIN(score) AS any_score
             FROM any_hits
             GROUP BY conversation_id
         )
         SELECT
             c.id,
             c.title,
             c.weight_id,
             (SELECT COUNT(*) FROM messages m
              WHERE m.conversation_id = c.id AND m.deleted_at IS NULL) AS message_count,
             c.created_at,
             c.updated_at
         FROM matched_convs mc
         INNER JOIN conversations c ON c.id = mc.conversation_id
         LEFT JOIN co_occur co ON co.conversation_id = c.id
         LEFT JOIN any_scores a ON a.conversation_id = c.id
         WHERE c.deleted_at IS NULL
         ORDER BY
             CASE WHEN co.co_score IS NOT NULL THEN 0 ELSE 1 END ASC,
             COALESCE(co.co_score, a.any_score, 0.0) ASC,
             c.updated_at DESC,
             c.id ASC
         LIMIT ?"
    );

    let mut q = diesel::sql_query(sql).into_boxed();
    for term in terms {
        q = q.bind::<Text, _>(term);
    }
    q = q
        .bind::<Text, _>(all_terms_expr)
        .bind::<Text, _>(any_terms_expr)
        .bind::<BigInt, _>(fetch_limit);

    q.load::<RankedConversationRow>(conn)
        .await
        .map_err(StorageError::db_err("failed to search conversations"))
}

/// Returns the subset of `conv_ids` whose title document matches all query terms together.
///
/// # Errors
/// Returns [`StorageError::Internal`] if querying SQLite fails.
async fn load_title_all_matched(
    conn: &mut AsyncSqliteConn,
    conv_ids: &[&str],
    all_terms_expr: &str,
) -> Result<HashSet<String>, StorageError> {
    let placeholders = in_placeholders(conv_ids.len());
    let sql = format!(
        "SELECT sd.conversation_id
         FROM search_fts
         INNER JOIN search_docs sd ON sd.id = search_fts.rowid
         WHERE search_fts MATCH ?
           AND sd.message_id IS NULL
           AND sd.conversation_id IN ({placeholders})"
    );
    let mut q = diesel::sql_query(sql)
        .into_boxed()
        .bind::<Text, _>(all_terms_expr);
    for id in conv_ids {
        q = q.bind::<Text, _>(*id);
    }
    let rows = q
        .load::<ConversationIdRow>(conn)
        .await
        .map_err(StorageError::db_err("failed to check title matches"))?;
    Ok(rows.into_iter().map(|r| r.conversation_id).collect())
}

/// Fetches sentinel-highlighted title strings for all matching conversations in `conv_ids`.
///
/// # Errors
/// Returns [`StorageError::Internal`] if querying SQLite fails.
async fn load_title_highlights(
    conn: &mut AsyncSqliteConn,
    conv_ids: &[&str],
    any_terms_expr: &str,
) -> Result<HashMap<String, String>, StorageError> {
    let placeholders = in_placeholders(conv_ids.len());
    let sql = format!(
        "SELECT
             sd.conversation_id,
             highlight(search_fts, 0, char(2), char(3)) AS highlighted_title
         FROM search_fts
         INNER JOIN search_docs sd ON sd.id = search_fts.rowid
         WHERE search_fts MATCH ?
           AND sd.message_id IS NULL
           AND sd.conversation_id IN ({placeholders})"
    );
    let mut q = diesel::sql_query(sql)
        .into_boxed()
        .bind::<Text, _>(any_terms_expr);
    for id in conv_ids {
        q = q.bind::<Text, _>(*id);
    }
    let rows = q
        .load::<TitleHighlightRow>(conn)
        .await
        .map_err(StorageError::db_err("failed to highlight search titles"))?;
    Ok(rows
        .into_iter()
        .map(|r| (r.conversation_id, r.highlighted_title))
        .collect())
}

/// Fetches the single highest-scoring active message snippet per conversation in `conv_ids` for
/// the given FTS5 `match_expr`.
///
/// # Errors
/// Returns [`StorageError::Internal`] if querying SQLite fails.
async fn load_best_message_snippets(
    conn: &mut AsyncSqliteConn,
    conv_ids: &[&str],
    match_expr: &str,
) -> Result<HashMap<String, (i64, String)>, StorageError> {
    let placeholders = in_placeholders(conv_ids.len());
    let sql = format!(
        "SELECT
             sd.conversation_id,
             sd.message_id AS message_id,
             snippet(search_fts, 1, char(2), char(3), '…', 24) AS highlighted_snippet
         FROM search_fts
         INNER JOIN search_docs sd ON sd.id = search_fts.rowid
         INNER JOIN messages m ON m.id = sd.message_id
         WHERE search_fts MATCH ?
           AND sd.message_id IS NOT NULL
           AND m.deleted_at IS NULL
           AND sd.conversation_id IN ({placeholders})
         ORDER BY bm25(search_fts, 4.0, 1.0) ASC, sd.message_id DESC"
    );
    let mut q = diesel::sql_query(sql)
        .into_boxed()
        .bind::<Text, _>(match_expr);
    for id in conv_ids {
        q = q.bind::<Text, _>(*id);
    }
    let rows = q
        .load::<MessageSnippetRow>(conn)
        .await
        .map_err(StorageError::db_err("failed to load search snippets"))?;

    let mut best = HashMap::with_capacity(conv_ids.len());
    for row in rows {
        best.entry(row.conversation_id)
            .or_insert((row.message_id, row.highlighted_snippet));
    }
    Ok(best)
}

/// Picks an `OR` expression over query terms that did NOT already match `conv_id`'s title so
/// cross-row hits surface the message snippet containing the missing term(s).
///
/// # Errors
/// Returns [`StorageError::Internal`] if querying SQLite fails.
async fn select_cross_row_message_expr(
    conn: &mut AsyncSqliteConn,
    conv_id: &str,
    terms: &[String],
) -> Result<Option<String>, StorageError> {
    if terms.len() <= 1 {
        return Ok(None);
    }
    let mut missing = Vec::new();
    for term in terms {
        let matched = load_title_all_matched(conn, &[conv_id], term).await?;
        if !matched.contains(conv_id) {
            missing.push(term.as_str());
        }
    }
    if missing.is_empty() {
        Ok(None)
    } else {
        Ok(Some(missing.join(" OR ")))
    }
}

/// Formats `count` comma-separated SQL `?` parameter placeholders for bounded `IN (...)` clauses.
fn in_placeholders(count: usize) -> String {
    vec!["?"; count].join(", ")
}

/// Sanitizes persisted message text for FTS5 indexing: strips assistant `<think>...</think>` blocks
/// (falling back to thinking text when a stopped reply has neither visible answer nor tool records),
/// unwraps `<python_run>` and `<mcp_call>` payloads without JSON keys or transport tags, strips
/// `\x02`/`\x03` highlight sentinels, and collapses whitespace.
fn sanitize_message_for_search(role: Role, raw: &str) -> String {
    let text = match role {
        Role::User => raw.to_string(),
        Role::Assistant => {
            let without_thinking = ParsedMessage::strip_thinking(raw);
            let unwrapped_python = unwrap_python_runs(&without_thinking);
            let unwrapped = unwrap_mcp_calls(&unwrapped_python);
            if unwrapped.trim().is_empty() {
                extract_thinking_fallback(raw)
            } else {
                unwrapped
            }
        }
    };
    collapse_whitespace(&strip_sentinels(&text))
}

/// Extracts all non-empty `<think>` reasoning text from `raw` when a stopped assistant reply has
/// no visible answer or tool output to index.
fn extract_thinking_fallback(raw: &str) -> String {
    let mut parts = Vec::new();
    let mut rest = raw;
    while let Some((_, after_open)) = rest.split_once(THINK_OPEN_TAG) {
        if let Some((inner, after_close)) = after_open.split_once(THINK_CLOSE_TAG) {
            let trimmed = inner.trim();
            if !trimmed.is_empty() {
                parts.push(trimmed.to_string());
            }
            rest = after_close;
        } else {
            let trimmed = after_open.trim();
            if !trimmed.is_empty() {
                parts.push(trimmed.to_string());
            }
            return parts.join(" ");
        }
    }
    if parts.is_empty()
        && let Some(thought) = ParsedMessage::parse(raw).thinking
    {
        return thought;
    }
    parts.join(" ")
}

/// Replaces `<python_run>{...}</python_run>` blocks with indexed code and summary output without
/// JSON field names or transport tags.
fn unwrap_python_runs(raw: &str) -> String {
    if !raw.contains(PYTHON_RUN_OPEN_TAG) {
        return raw.to_string();
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some((before, after_open)) = rest.split_once(PYTHON_RUN_OPEN_TAG) {
        out.push_str(before);
        let Some((json, after_close)) = after_open.split_once(PYTHON_RUN_CLOSE_TAG) else {
            rest = "";
            break;
        };
        if let Ok(record) = serde_json::from_str::<PythonRunRecord>(json) {
            push_spaced(&mut out, &record.code);
            push_spaced(&mut out, &record.summary_text());
        }
        rest = after_close;
    }
    push_spaced(&mut out, rest);
    out
}

/// Replaces `<mcp_call>{...}</mcp_call>` blocks with indexed server name, tool name, and output
/// summary without JSON field names or transport tags.
fn unwrap_mcp_calls(raw: &str) -> String {
    if !raw.contains(MCP_CALL_OPEN_TAG) {
        return raw.to_string();
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some((before, after_open)) = rest.split_once(MCP_CALL_OPEN_TAG) {
        out.push_str(before);
        let Some((json, after_close)) = after_open.split_once(MCP_CALL_CLOSE_TAG) else {
            rest = "";
            break;
        };
        if let Ok(record) = serde_json::from_str::<McpCallRecord>(json) {
            push_spaced(&mut out, &record.server_name);
            push_spaced(&mut out, &record.tool_name);
            push_spaced(&mut out, &record.summary_text());
        }
        rest = after_close;
    }
    push_spaced(&mut out, rest);
    out
}

/// Appends `segment` to `out` separated by a single space when both are non-empty.
fn push_spaced(out: &mut String, segment: &str) {
    let trimmed = segment.trim();
    if trimmed.is_empty() {
        return;
    }
    if !out.is_empty() && !out.ends_with(char::is_whitespace) {
        out.push(' ');
    }
    out.push_str(trimmed);
}

/// Replaces reserved FTS5 highlight sentinel control chars (`\x02`/`\x03`) with spaces.
fn strip_sentinels(text: &str) -> String {
    if !text.contains(HIGHLIGHT_OPEN) && !text.contains(HIGHLIGHT_CLOSE) {
        return text.to_string();
    }
    text.replace([HIGHLIGHT_OPEN, HIGHLIGHT_CLOSE], " ")
}

/// Collapses runs of whitespace into single ASCII spaces.
fn collapse_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Builds deduplicated, bounded safe FTS5 phrase-prefix atoms (`"tok1 tok2"*`) from `raw_query`.
///
/// Punctuation and FTS5 operators are never emitted unquoted, so adversarial inputs never trigger
/// FTS5 syntax errors and pure-punctuation queries return an empty list.
fn build_fts_terms(raw_query: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut terms = Vec::new();
    for raw_word in raw_query.split_whitespace() {
        let sub_tokens: Vec<&str> = raw_word
            .split(|ch: char| !ch.is_alphanumeric())
            .filter(|part| !part.is_empty())
            .collect();
        if sub_tokens.is_empty() {
            continue;
        }
        let phrase = sub_tokens.join(" ");
        let key = phrase.to_lowercase();
        if seen.insert(key) {
            terms.push(format!("\"{phrase}\"*"));
            if terms.len() >= MAX_SEARCH_TERMS {
                break;
            }
        }
    }
    terms
}

/// Parses an FTS5 `\x02`/`\x03`-delimited string into contiguous plain and matched spans.
fn parse_marked_spans(raw: &str) -> Vec<SearchTextSpan> {
    let mut spans: Vec<SearchTextSpan> = Vec::new();
    let mut current = String::new();
    let mut matched = false;

    let flush = |spans: &mut Vec<SearchTextSpan>, buf: &mut String, is_matched: bool| {
        if buf.is_empty() {
            return;
        }
        if let Some(last) = spans.last_mut()
            && last.matched == is_matched
        {
            last.text.push_str(buf);
        } else {
            spans.push(SearchTextSpan {
                text: std::mem::take(buf),
                matched: is_matched,
            });
        }
        buf.clear();
    };

    for ch in raw.chars() {
        match ch {
            HIGHLIGHT_OPEN => {
                flush(&mut spans, &mut current, matched);
                matched = true;
            }
            HIGHLIGHT_CLOSE => {
                flush(&mut spans, &mut current, matched);
                matched = false;
            }
            other => current.push(other),
        }
    }
    flush(&mut spans, &mut current, matched);
    spans
}

/// Windows parsed message snippet spans tightly around the first matched span so matched terms
/// stay visible inside narrow 2-line sidebar rows without clipping.
fn window_snippet_spans(spans: Vec<SearchTextSpan>) -> Vec<SearchTextSpan> {
    if spans.is_empty() {
        return spans;
    }

    // Flatten into (char, matched) pairs so word-boundary slicing never breaks UTF-8 or span tags.
    let mut chars: Vec<(char, bool)> = Vec::new();
    for span in spans {
        for ch in span.text.chars() {
            chars.push((ch, span.matched));
        }
    }
    let total = chars.len();
    let first_match = chars.iter().position(|(_, matched)| *matched).unwrap_or(0);

    // Trim excess leading context before the first matched span on a clean word boundary.
    let mut start = 0usize;
    let mut prepend_ellipsis = false;
    if first_match > SNIPPET_LEADING_CHARS {
        let target = first_match - SNIPPET_LEADING_CHARS;
        let word_start = (target..first_match)
            .find(|&idx| chars[idx].0.is_whitespace())
            .and_then(|ws| (ws + 1..=first_match).find(|&idx| !chars[idx].0.is_whitespace()))
            .unwrap_or(target);
        start = word_start;
        prepend_ellipsis = true;
    }

    // Strip any duplicate leading ellipsis/whitespace when we prepend our own ellipsis.
    while prepend_ellipsis
        && start < first_match
        && (chars[start].0 == '…' || chars[start].0.is_whitespace())
    {
        start += 1;
    }

    // Cap total length cleanly while keeping at least the first matched span visible.
    let slice = &chars[start..total];
    let budget = if prepend_ellipsis {
        SNIPPET_MAX_CHARS.saturating_sub(1)
    } else {
        SNIPPET_MAX_CHARS
    };
    let (end, append_ellipsis) = if slice.len() > budget {
        let mut cut = budget.saturating_sub(1);
        let first_match_end = slice
            .iter()
            .enumerate()
            .skip_while(|(_, (_, m))| !*m)
            .take_while(|(_, (_, m))| *m)
            .last()
            .map(|(idx, _)| idx + 1)
            .unwrap_or(0);
        if cut > first_match_end
            && let Some(ws) = (first_match_end..=cut)
                .rev()
                .find(|&idx| slice[idx].0.is_whitespace())
        {
            cut = ws;
        }
        while cut > 0 && (slice[cut - 1].0.is_whitespace() || slice[cut - 1].0 == '…') {
            cut -= 1;
        }
        (cut, true)
    } else {
        (slice.len(), false)
    };

    // Rebuild merged SearchTextSpan values with clean leading/trailing ellipses.
    let mut result: Vec<SearchTextSpan> = Vec::new();
    if prepend_ellipsis {
        result.push(SearchTextSpan {
            text: ELLIPSIS.to_string(),
            matched: false,
        });
    }
    for &(ch, is_matched) in &slice[..end] {
        if let Some(last) = result.last_mut()
            && last.matched == is_matched
        {
            last.text.push(ch);
        } else {
            result.push(SearchTextSpan {
                text: ch.to_string(),
                matched: is_matched,
            });
        }
    }
    if append_ellipsis {
        let already_ends = result
            .last()
            .is_some_and(|last| last.text.ends_with(ELLIPSIS));
        if !already_ends {
            if let Some(last) = result.last_mut()
                && !last.matched
            {
                last.text.push_str(ELLIPSIS);
            } else {
                result.push(SearchTextSpan {
                    text: ELLIPSIS.to_string(),
                    matched: false,
                });
            }
        }
    }
    result
}
