// Browser helpers for validating, uploading, previewing, and formatting local chat attachments.
import { HttpError, requestJson } from '../shared/api.js';

/**
 * @typedef {'code' | 'text' | 'markdown' | 'json' | 'csv' | 'pdf' | 'image'} AttachmentKind
 * @typedef {{
 *   id: string;
 *   filename: string;
 *   kind: AttachmentKind;
 *   media_type: string;
 *   size_bytes: number;
 *   extracted_chars: number;
 *   page_count?: number | null;
 *   image_width?: number | null;
 *   image_height?: number | null;
 *   truncated: boolean;
 *   created_at: number;
 * }} AttachmentSummary
 * @typedef {{
 *   summary: AttachmentSummary;
 *   content_text: string;
 * }} AttachmentDetail
 */

export const MAX_ATTACHMENTS_PER_MESSAGE = 5;
export const MAX_TEXT_UPLOAD_BYTES = 2 * 1024 * 1024;
export const MAX_PDF_UPLOAD_BYTES = 10 * 1024 * 1024;
export const MAX_IMAGE_UPLOAD_BYTES = 10 * 1024 * 1024;
export const MAX_TOTAL_IMAGE_BYTES = 20 * 1024 * 1024;

export const ACCEPT_ATTACHMENTS = [
  '.png',
  '.jpg',
  '.jpeg',
  '.webp',
  '.gif',
  'image/png',
  'image/jpeg',
  'image/webp',
  'image/gif',
  '.pdf',
  '.csv',
  '.tsv',
  '.json',
  '.jsonl',
  '.ndjson',
  '.md',
  '.markdown',
  '.mdx',
  '.txt',
  '.log',
  '.ini',
  '.cfg',
  '.conf',
  '.env',
  '.properties',
  '.diff',
  '.patch',
  '.rs',
  '.py',
  '.js',
  '.mjs',
  '.cjs',
  '.ts',
  '.mts',
  '.cts',
  '.jsx',
  '.tsx',
  '.svelte',
  '.vue',
  '.html',
  '.htm',
  '.css',
  '.scss',
  '.sass',
  '.less',
  '.xml',
  '.svg',
  '.yaml',
  '.yml',
  '.toml',
  '.sql',
  '.sh',
  '.bash',
  '.zsh',
  '.c',
  '.h',
  '.cc',
  '.cpp',
  '.hpp',
  '.cs',
  '.java',
  '.kt',
  '.go',
  '.rb',
  '.php',
  '.swift',
  '.r',
  '.lua',
  '.zig',
  '.proto',
  '.graphql',
  '.tf',
  '.just'
].join(',');

const IMAGE_EXTENSIONS = new Set(['png', 'jpg', 'jpeg', 'webp', 'gif']);
const IMAGE_MIME_EXTENSIONS = new Map([
  ['image/png', 'png'],
  ['image/jpeg', 'jpg'],
  ['image/webp', 'webp'],
  ['image/gif', 'gif']
]);

const SPECIAL_NAMES = new Set([
  'dockerfile',
  'makefile',
  'justfile',
  'gemfile',
  'rakefile',
  'procfile',
  'brewfile',
  'readme',
  'license',
  'changelog',
  'authors',
  'notice',
  '.gitignore',
  '.env',
  '.editorconfig',
  '.dockerignore',
  '.npmrc'
]);

const SUPPORTED_EXTENSIONS = new Set([
  'png',
  'jpg',
  'jpeg',
  'webp',
  'gif',
  'pdf',
  'csv',
  'tsv',
  'json',
  'jsonl',
  'ndjson',
  'md',
  'markdown',
  'mdx',
  'txt',
  'log',
  'ini',
  'cfg',
  'conf',
  'env',
  'properties',
  'diff',
  'patch',
  'lock',
  'rs',
  'py',
  'js',
  'mjs',
  'cjs',
  'ts',
  'mts',
  'cts',
  'jsx',
  'tsx',
  'svelte',
  'vue',
  'html',
  'htm',
  'css',
  'scss',
  'sass',
  'less',
  'xml',
  'svg',
  'yaml',
  'yml',
  'toml',
  'sql',
  'sh',
  'bash',
  'zsh',
  'fish',
  'ps1',
  'bat',
  'cmd',
  'c',
  'h',
  'cc',
  'cpp',
  'cxx',
  'hpp',
  'hh',
  'cs',
  'java',
  'kt',
  'kts',
  'scala',
  'go',
  'rb',
  'php',
  'swift',
  'm',
  'mm',
  'r',
  'lua',
  'pl',
  'pm',
  'ex',
  'exs',
  'erl',
  'hrl',
  'hs',
  'ml',
  'mli',
  'clj',
  'cljs',
  'dart',
  'zig',
  'nim',
  'v',
  'elm',
  'fs',
  'fsx',
  'groovy',
  'gradle',
  'tf',
  'hcl',
  'proto',
  'graphql',
  'gql',
  'prisma',
  'nix',
  'dockerfile',
  'makefile',
  'cmake',
  'just'
]);

/** Extract the lowercase file extension from a filename, or empty string if none.
 * @param {string} filename */
function extensionOf(filename) {
  const leaf = filename.split(/[/\\]/).pop()?.trim().toLowerCase() ?? '';
  const dot = leaf.lastIndexOf('.');
  if (dot <= 0 || dot === leaf.length - 1) return '';
  return leaf.slice(dot + 1);
}

/** Return true when `file` matches a supported raster image extension or MIME type.
 * @param {{ name?: string; type?: string }} file */
export function isImageFile(file) {
  const ext = extensionOf(file.name || '');
  if (IMAGE_EXTENSIONS.has(ext)) return true;
  const mime = (file.type || '').split(';')[0].trim().toLowerCase();
  return IMAGE_MIME_EXTENSIONS.has(mime);
}

/** Ensure clipboard-pasted images without an extension carry a clean filename for multipart upload.
 * @param {File} file
 * @returns {File} */
export function normalizeAttachmentFile(file) {
  if (!isImageFile(file)) return file;
  const trimmed = (file.name || '').trim();
  if (trimmed && extensionOf(trimmed)) return file;
  const mime = (file.type || '').split(';')[0].trim().toLowerCase();
  const ext = IMAGE_MIME_EXTENSIONS.get(mime) ?? 'png';
  const name = trimmed ? `${trimmed}.${ext}` : `pasted-image.${ext}`;
  return new File([file], name, {
    type: file.type || `image/${ext === 'jpg' ? 'jpeg' : ext}`,
    lastModified: file.lastModified
  });
}

/** Build the same-origin content URL for a stored image attachment.
 * @param {string} id */
export function attachmentContentUrl(id) {
  return `/api/attachments/${encodeURIComponent(id)}/content`;
}

/** Format a file byte count in concise plain English (e.g. `842 B`, `14.2 KB`, `1.2 MB`).
 * @param {number} sizeBytes */
export function formatAttachmentBytes(sizeBytes) {
  if (!Number.isFinite(sizeBytes) || sizeBytes <= 0) return '0 B';
  if (sizeBytes < 1024) return `${Math.round(sizeBytes)} B`;
  const kb = sizeBytes / 1024;
  if (kb < 1024) return `${kb >= 100 ? Math.round(kb) : kb.toFixed(1).replace(/\.0$/, '')} KB`;
  const mb = kb / 1024;
  return `${mb >= 100 ? Math.round(mb) : mb.toFixed(1).replace(/\.0$/, '')} MB`;
}

/** Format plain metadata for an attachment chip, image lightbox, or thread row.
 * @param {Pick<AttachmentSummary, 'size_bytes' | 'page_count'> & Partial<Pick<AttachmentSummary, 'kind' | 'image_width' | 'image_height'>>} summary */
export function formatAttachmentMeta(summary) {
  const size = formatAttachmentBytes(summary.size_bytes);
  if (summary.kind === 'image') {
    if (
      typeof summary.image_width === 'number' &&
      summary.image_width > 0 &&
      typeof summary.image_height === 'number' &&
      summary.image_height > 0
    ) {
      return `${summary.image_width} × ${summary.image_height} · ${size}`;
    }
    return size;
  }
  if (typeof summary.page_count === 'number' && summary.page_count > 0) {
    const unit = summary.page_count === 1 ? 'page' : 'pages';
    return `${size} · ${summary.page_count} ${unit}`;
  }
  return size;
}

/** Validate a local file before uploading, returning a plain-English error message or `null`.
 * @param {{ name: string; size: number; type?: string }} file
 * @param {number} existingCount
 * @param {number} [existingImageBytes]
 * @returns {string | null} */
export function validateClientFile(file, existingCount, existingImageBytes = 0) {
  if (existingCount >= MAX_ATTACHMENTS_PER_MESSAGE) {
    return `You can attach at most ${MAX_ATTACHMENTS_PER_MESSAGE} files per message.`;
  }
  const image = isImageFile(file);
  const leaf = (file.name || '').split(/[/\\]/).pop()?.trim().toLowerCase() ?? '';
  if (!leaf && !image) return 'Attachment filename is invalid.';
  const ext = extensionOf(leaf);
  if (!image && !SPECIAL_NAMES.has(leaf) && !SUPPORTED_EXTENSIONS.has(ext)) {
    return 'Unsupported file type. Attach images, code, plain text, Markdown, JSON, CSV, or PDF files.';
  }
  if (file.size === 0) return 'File is empty.';
  if (image) {
    if (file.size > MAX_IMAGE_UPLOAD_BYTES) {
      return 'Image exceeds the 10 MB size limit.';
    }
    if (existingImageBytes + file.size > MAX_TOTAL_IMAGE_BYTES) {
      return 'Combined images exceed the 20 MB limit per message.';
    }
    return null;
  }
  const maxBytes = ext === 'pdf' ? MAX_PDF_UPLOAD_BYTES : MAX_TEXT_UPLOAD_BYTES;
  if (file.size > maxBytes) {
    return ext === 'pdf'
      ? 'PDF exceeds the 10 MB size limit.'
      : 'File exceeds the 2 MB limit for text and data files.';
  }
  return null;
}

/** Upload one local file via `POST /api/attachments` and return its staged summary.
 * @param {File} file
 * @param {AbortSignal} [signal]
 * @returns {Promise<AttachmentSummary>} */
export async function uploadAttachment(file, signal) {
  const form = new FormData();
  form.append('file', file, file.name);
  const response = await fetch('/api/attachments', {
    method: 'POST',
    body: form,
    signal
  });
  const text = await response.text();
  if (!response.ok) throw new HttpError(response.status, text || `HTTP ${response.status}`);
  if (!text) throw new Error('Missing attachment response.');
  return /** @type {AttachmentSummary} */ (JSON.parse(text));
}

/** Fetch one attachment's metadata and full extracted text via `GET /api/attachments/{id}`.
 * @param {string} id
 * @param {AbortSignal} [signal]
 * @returns {Promise<AttachmentDetail>} */
export async function getAttachmentDetail(id, signal) {
  const detail = await requestJson(
    /** @type {`/api/${string}`} */ (`/api/attachments/${encodeURIComponent(id)}`),
    { signal }
  );
  if (!detail) throw new Error('Missing attachment detail.');
  return /** @type {AttachmentDetail} */ (detail);
}

/** Soft-delete one unstaged draft attachment via `DELETE /api/attachments/{id}`.
 * @param {string} id
 * @param {AbortSignal} [signal] */
export async function deleteStagedAttachment(id, signal) {
  await requestJson(
    /** @type {`/api/${string}`} */ (`/api/attachments/${encodeURIComponent(id)}`),
    { method: 'DELETE', signal }
  );
}
