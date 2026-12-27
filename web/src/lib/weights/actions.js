// Hub downloads send the complete file list for the selected repository precision.
/**
 * @param {import('./types').Action} action
 * @param {Pick<import('./types').Variant, 'id'|'repo'|'files'|'size_bytes'|'quantization'>} row
 * @param {Pick<import('./types').HubRepo, 'name'|'license'>} [hubRepo]
 * @returns {{path: `/api/${string}`, options: {method: string, body?: unknown}}}
 */
export function actionRequest(action, row, hubRepo) {
  if (action === 'unload') return { path: '/api/weights/unload', options: { method: 'POST' } };
  if (action === 'download' && hubRepo) {
    const { repo, files, size_bytes, quantization } = row;
    return {
      path: '/api/weights/download',
      options: {
        method: 'POST',
        body: {
          repo,
          display_name: hubRepo.name,
          files,
          size_bytes,
          quantization,
          license: hubRepo.license ?? null
        }
      }
    };
  }
  const id = encodeURIComponent(row.id);
  if (action === 'delete') return { path: `/api/weights/${id}`, options: { method: 'DELETE' } };
  return { path: `/api/weights/${id}/${action}`, options: { method: 'POST' } };
}
