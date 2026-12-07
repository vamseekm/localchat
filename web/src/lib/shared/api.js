// JSON transport for the local HTTP API.

/** An unsuccessful HTTP response with the server's status and message. */
export class HttpError extends Error {
  /** @param {number} status @param {string} message */
  constructor(status, message) {
    super(message);
    this.status = status;
  }
}

/**
 * Read a JSON response or return undefined for an empty response.
 * Failed requests throw the server's plain-text error or the HTTP status.
 * @template T
 * @param {`/api/${string}`} path
 * @param {Omit<RequestInit, 'body'> & { body?: unknown }} [options]
 * @returns {Promise<T | undefined>}
 */
export async function requestJson(path, { body, headers, ...options } = {}) {
  const requestHeaders = new Headers(headers);
  if (body !== undefined) requestHeaders.set('Content-Type', 'application/json');
  const response = await fetch(path, {
    ...options,
    headers: requestHeaders,
    body: JSON.stringify(body)
  });
  const text = await response.text();
  if (!response.ok) throw new HttpError(response.status, text || `HTTP ${response.status}`);
  return text ? JSON.parse(text) : undefined;
}
