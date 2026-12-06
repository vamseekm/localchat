// Hub downloads need the complete file list from the selected precision's publisher.
/**
 * @param {import('./types').Action} action
 * @param {Pick<import('./types').Variant, 'id'|'repo'|'files'|'size_bytes'|'quantization'>} row
 * @param {Pick<import('./types').Group, 'display_name'> & {sources: {repo:string, license:string|null}[]}} [group]
 * @returns {{path: `/api/${string}`, options: {method: string, body?: unknown}}}
 */
export function actionRequest(action, row, group) {
  if (action === 'download' && group) {
    const {repo, files, size_bytes, quantization} = row;
    const license = group.sources.find(source => source.repo === repo)?.license ?? null;
    return {path: '/api/weights/download', options: {method: 'POST', body: {
      repo, display_name: group.display_name, files, size_bytes, quantization, license
    }}};
  }
  const id = encodeURIComponent(row.id);
  if (action === 'delete') return {path: `/api/weights/${id}`, options: {method: 'DELETE'}};
  return {path: `/api/weights/${id}/${action}`, options: {method: 'POST'}};
}
