// Hub downloads send the complete file list for the selected repository precision.
/**
 * Build the HTTP request for a weights row action, optionally pairing a Hub Vision sidecar.
 * @param {import('./types').Action} action
 * @param {Pick<import('./types').Variant, 'id'|'repo'|'files'|'size_bytes'|'quantization'>} row
 * @param {Pick<import('./types').HubRepo, 'name'|'license'>} [hubRepo]
 * @param {import('./types').VisionDownloadOption | null} [visionOption]
 * @returns {{path: `/api/${string}`, options: {method: string, body?: unknown}}}
 */
export function actionRequest(action, row, hubRepo, visionOption = null) {
  if (action === 'unload') return { path: '/api/weights/unload', options: { method: 'POST' } };
  if (action === 'download' && hubRepo) {
    const { repo, files, size_bytes, quantization } = row;
    /** @type {Record<string, unknown>} */
    const body = {
      repo,
      display_name: hubRepo.name,
      files,
      size_bytes,
      quantization,
      license: hubRepo.license ?? null
    };
    if (visionOption && visionOption.files?.length) {
      body.vision_files = visionOption.files;
      body.vision_size_bytes = visionOption.size_bytes;
      body.vision_quantization = visionOption.quantization ?? null;
    }
    return {
      path: '/api/weights/download',
      options: { method: 'POST', body }
    };
  }
  const id = encodeURIComponent(row.id);
  if (action === 'delete') return { path: `/api/weights/${id}`, options: { method: 'DELETE' } };
  return { path: `/api/weights/${id}/${action}`, options: { method: 'POST' } };
}

/**
 * Build a standalone Hugging Face Vision sidecar download request.
 * @param {string} repo
 * @param {string | null | undefined} displayName
 * @param {import('./types').VisionDownloadOption} sidecar
 * @returns {{path: `/api/${string}`, options: {method: string, body: unknown}}}
 */
export function visionDownloadRequest(repo, displayName, sidecar) {
  return {
    path: '/api/weights/vision/download',
    options: {
      method: 'POST',
      body: {
        repo,
        display_name: displayName || null,
        files: sidecar.files,
        size_bytes: sidecar.size_bytes,
        quantization: sidecar.quantization ?? null
      }
    }
  };
}

/**
 * Build a lifecycle request (`download`, `pause`, `cancel`, or `delete`) for a tracked Vision sidecar ID.
 * @param {import('./types').VisionAction} action
 * @param {string} sidecarId
 * @returns {{path: `/api/${string}`, options: {method: string}}}
 */
export function visionActionRequest(action, sidecarId) {
  const id = encodeURIComponent(sidecarId);
  if (action === 'delete') return { path: `/api/weights/${id}`, options: { method: 'DELETE' } };
  return { path: `/api/weights/${id}/${action}`, options: { method: 'POST' } };
}
