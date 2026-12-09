// Small browser clipboard helper shared by Chat replies and Settings storage paths.

/** Copy plain text to the system clipboard, returning false when unavailable or denied. */
export async function copyText(text: string): Promise<boolean> {
  if (!text || typeof navigator === 'undefined' || !navigator.clipboard?.writeText) return false;
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return false;
  }
}
