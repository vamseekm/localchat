// Browser helper for running Python code blocks in the embedded sandbox and formatting output.
import { requestJson } from '../shared/api.js';

/**
 * @typedef {'completed' | 'failed' | 'timed_out' | 'limit_exceeded'} SandboxRunStatus
 * @typedef {{
 *   status: SandboxRunStatus;
 *   stdout: string;
 *   stderr: string;
 *   result: string | null;
 *   duration_ms: number;
 *   truncated: boolean;
 * }} SandboxRunResponse
 * @typedef {SandboxRunResponse & { code: string }} PythonRunRecord
 */

const RUNNABLE_LANGUAGES = new Set(['python', 'py', 'python3']);
const MAX_PREVIEW_CHARS = 64;

/** Check whether a Markdown fence language should offer the manual Run action.
 * @param {string} language */
export function isRunnablePython(language) {
  return RUNNABLE_LANGUAGES.has(language.trim().toLowerCase());
}

/** Run Python source code in the embedded backend sandbox with optional cancellation and
 * conversation attachment mounts.
 * @param {string} code
 * @param {AbortSignal} [signal]
 * @param {string} [conversationId]
 * @returns {Promise<SandboxRunResponse>} */
export async function runPython(code, signal, conversationId) {
  const body = conversationId
    ? { language: 'python', code, conversation_id: conversationId }
    : { language: 'python', code };
  const response = await requestJson('/api/sandbox/run', {
    method: 'POST',
    body,
    signal
  });
  if (!response) throw new Error('Missing sandbox response.');
  return /** @type {SandboxRunResponse} */ (response);
}

/** Pick the first or last non-empty line from multiline text and cap its display length.
 * @param {string} text
 * @param {'first' | 'last'} edge */
function clipLine(text, edge) {
  const lines = text.split(/\r?\n/).map(line => line.trim()).filter(Boolean);
  if (!lines.length) return '';
  const chosen = edge === 'last' ? lines[lines.length - 1] : lines[0];
  return chosen.length > MAX_PREVIEW_CHARS ? `${chosen.slice(0, MAX_PREVIEW_CHARS - 3)}...` : chosen;
}

/** Build a concise one-line preview for a collapsed automatic Python run header.
 * @param {SandboxRunResponse} run */
export function formatRunPreview(run) {
  if (run.status === 'timed_out') return 'Timed out';
  if (run.status === 'limit_exceeded') return 'Limit exceeded';
  if (run.status === 'failed') return clipLine(run.stderr, 'first') || 'Failed';
  if (run.result && run.result.trim()) return clipLine(run.result, 'first');
  if (run.stdout && run.stdout.trim()) return clipLine(run.stdout, 'last');
  return '';
}

/** Format captured sandbox output or error details for display inside a code card.
 * @param {SandboxRunResponse} run
 * @returns {{ text: string; isError: boolean }} */
export function formatRunOutput(run) {
  const stdout = run.stdout.trimEnd();
  const stderr = run.stderr.trimEnd();
  const result = run.result?.trim() ?? '';
  const isError = run.status !== 'completed';
  const parts = [];

  if (stdout) parts.push(stdout);
  if (!isError && result && result !== stdout.trim()) parts.push(result);
  if (stderr) parts.push(stderr);
  if (run.truncated) parts.push('(output truncated)');

  if (parts.length) return { text: parts.join('\n'), isError };
  if (run.status === 'timed_out') return { text: 'Execution timed out.', isError: true };
  if (run.status === 'limit_exceeded') return { text: 'Execution resource limit exceeded.', isError: true };
  if (run.status === 'failed') return { text: 'Execution failed.', isError: true };
  return { text: '(no output)', isError: false };
}
