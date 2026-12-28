import assert from 'node:assert/strict';
import test from 'node:test';
import {
  MAX_ATTACHMENTS_PER_MESSAGE,
  MAX_IMAGE_UPLOAD_BYTES,
  MAX_PDF_UPLOAD_BYTES,
  MAX_TEXT_UPLOAD_BYTES,
  MAX_TOTAL_IMAGE_BYTES,
  attachmentContentUrl,
  deleteStagedAttachment,
  formatAttachmentBytes,
  formatAttachmentMeta,
  getAttachmentDetail,
  isImageFile,
  normalizeAttachmentFile,
  uploadAttachment,
  validateClientFile
} from '../../src/lib/chat/attachments.js';

test('formats attachment bytes, image dimensions, and metadata cleanly in plain English', () => {
  assert.equal(formatAttachmentBytes(0), '0 B');
  assert.equal(formatAttachmentBytes(842), '842 B');
  assert.equal(formatAttachmentBytes(14_540), '14.2 KB');
  assert.equal(formatAttachmentBytes(1_258_291), '1.2 MB');

  assert.equal(
    formatAttachmentMeta({ size_bytes: 14_540, page_count: null }),
    '14.2 KB'
  );
  assert.equal(
    formatAttachmentMeta({ size_bytes: 1_258_291, page_count: 1 }),
    '1.2 MB · 1 page'
  );
  assert.equal(
    formatAttachmentMeta({ size_bytes: 1_258_291, page_count: 8 }),
    '1.2 MB · 8 pages'
  );
  assert.equal(
    formatAttachmentMeta({ kind: 'image', size_bytes: 204_800, page_count: null, image_width: 1200, image_height: 800 }),
    '1200 × 800 · 200 KB'
  );
  assert.equal(attachmentContentUrl('att/1'), '/api/attachments/att%2F1/content');
});

test('validates file count, images, extension allowlist, empty files, and format size limits', () => {
  assert.equal(validateClientFile({ name: 'sales.csv', size: 128 }, 0), null);
  assert.equal(validateClientFile({ name: 'Makefile', size: 64 }, 0), null);
  assert.equal(validateClientFile({ name: '.gitignore', size: 32 }, 0), null);
  assert.equal(validateClientFile({ name: 'report.pdf', size: MAX_PDF_UPLOAD_BYTES }, 0), null);
  assert.equal(validateClientFile({ name: 'diagram.png', size: MAX_IMAGE_UPLOAD_BYTES }, 0), null);
  assert.equal(validateClientFile({ name: 'photo.jpg', size: 4096 }, 0), null);
  assert.equal(validateClientFile({ name: 'chart.webp', size: 4096 }, 0), null);
  assert.equal(validateClientFile({ name: 'clip.gif', size: 4096 }, 0), null);
  assert.equal(validateClientFile({ name: '', type: 'image/png', size: 2048 }, 0), null);
  assert.equal(isImageFile({ name: 'photo.JPG' }), true);
  assert.equal(isImageFile({ name: '', type: 'image/webp' }), true);
  assert.equal(isImageFile({ name: 'notes.md', type: 'text/markdown' }), false);

  const pasted = normalizeAttachmentFile(new File([new Uint8Array([1, 2, 3])], '', { type: 'image/png' }));
  assert.equal(pasted.name, 'pasted-image.png');

  assert.match(
    validateClientFile({ name: 'extra.txt', size: 10 }, MAX_ATTACHMENTS_PER_MESSAGE) ?? '',
    /at most 5 files/
  );
  assert.match(
    validateClientFile({ name: 'archive.exe', size: 1024 }, 0) ?? '',
    /Unsupported file type/
  );
  assert.match(
    validateClientFile({ name: 'empty.csv', size: 0 }, 0) ?? '',
    /empty/
  );
  assert.match(
    validateClientFile({ name: 'huge.csv', size: MAX_TEXT_UPLOAD_BYTES + 1 }, 0) ?? '',
    /2 MB/
  );
  assert.match(
    validateClientFile({ name: 'huge.pdf', size: MAX_PDF_UPLOAD_BYTES + 1 }, 0) ?? '',
    /10 MB/
  );
  assert.match(
    validateClientFile({ name: 'huge.png', size: MAX_IMAGE_UPLOAD_BYTES + 1 }, 0) ?? '',
    /10 MB/
  );
  assert.match(
    validateClientFile({ name: 'third.png', size: 6 * 1024 * 1024 }, 2, MAX_TOTAL_IMAGE_BYTES - 4 * 1024 * 1024) ?? '',
    /20 MB/
  );
});

test('uploads, fetches detail, and deletes staged attachments via /api/attachments', async t => {
  const summary = {
    id: 'att-1',
    filename: 'sales.csv',
    kind: /** @type {const} */ ('csv'),
    media_type: 'text/csv',
    size_bytes: 20,
    extracted_chars: 20,
    page_count: null,
    truncated: false,
    created_at: 1_700_000_000_000
  };
  const detail = { summary, content_text: 'a,b\n1,2\n' };
  const calls = [];

  t.mock.method(
    globalThis,
    'fetch',
    async (/** @type {string} */ path, /** @type {RequestInit} */ options) => {
      calls.push({ path, method: options?.method ?? 'GET', body: options?.body });
      if (path === '/api/attachments' && options?.method === 'POST') {
        assert.ok(options.body instanceof FormData);
        return Response.json(summary, { status: 201 });
      }
      if (path === '/api/attachments/att-1' && (!options?.method || options.method === 'GET')) {
        return Response.json(detail);
      }
      if (path === '/api/attachments/att-1' && options?.method === 'DELETE') {
        return new Response(null, { status: 204 });
      }
      throw new Error(`unexpected fetch ${path}`);
    }
  );

  const file = new File(['a,b\n1,2\n'], 'sales.csv', { type: 'text/csv' });
  assert.deepEqual(await uploadAttachment(file), summary);
  assert.deepEqual(await getAttachmentDetail('att-1'), detail);
  await deleteStagedAttachment('att-1');
  assert.equal(calls.length, 3);
});
