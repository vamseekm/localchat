// Display values shared by catalog rows and Hub precision rows.
const KB = 1024;
const MB = KB * KB;
const GB = KB * MB;
const integer = new Intl.NumberFormat('en-US', {
  useGrouping: false, maximumFractionDigits: 0, roundingMode: 'halfEven'
});
const decimal = new Intl.NumberFormat('en-US', {
  useGrouping: false, minimumFractionDigits: 1, maximumFractionDigits: 1, roundingMode: 'halfEven'
});

/** @param {number} value */
export function bytes(value) {
  if (value >= GB) return decimal.format(value / GB) + ' GB';
  if (value >= MB) return integer.format(value / MB) + ' MB';
  if (value >= KB) return integer.format(value / KB) + ' KB';
  return value + ' B';
}

/** @param {number} remaining @param {number} rate */
function timeLeft(remaining, rate) {
  if (remaining <= 0 || rate === 0) return '';
  const seconds = Math.ceil(remaining / rate);
  if (seconds < 60) return '<1m left';
  const minutes = Math.ceil(seconds / 60);
  if (minutes < 60) return minutes + 'm left';
  return Math.floor(minutes / 60) + 'h ' + String(minutes % 60).padStart(2,'0') + 'm left';
}

/**
 * @param {Extract<import('./types').Transfer, {state:'downloading'|'paused'}>} transfer
 * @param {number} fallback
 */
export function transferProgress(transfer, fallback) {
  const total = transfer.total_bytes ?? fallback;
  const done = transfer.downloaded_bytes;
  const ratio = total ? Math.fround(Math.min(done / total, 1)) : 0;
  const percent = Math.round(Math.fround(ratio * 100));
  const amount = bytes(done) + ' / ' + bytes(total) + ' · ' + percent + '%';
  if (transfer.state === 'paused') return {ratio, amount, status:'Paused'};

  const rate = transfer.bytes_per_sec;
  const speed = rate >= MB ? decimal.format(rate / MB) + ' MB/s' : bytes(rate) + '/s';
  const status = [speed, timeLeft(total - done, rate)].filter(Boolean).join(' · ');
  return {ratio, amount, status};
}

/** @param {number} count */
function compactCount(count) {
  if (count >= 1_000_000) return decimal.format(count / 1_000_000) + 'M';
  if (count >= 1000) return decimal.format(count / 1000) + 'K';
  return String(count);
}

/** @param {number} tokens */
export function contextLength(tokens) {
  if (tokens >= MB) return Math.floor(tokens / MB) + 'M';
  if (tokens >= KB) return Math.floor(tokens / KB) + 'K';
  return String(tokens);
}

/** @param {import('./types').Group} group */
export function groupMetadata(group) {
  const first = group.sources[0];
  const repo = group.base_repo?.trim() || first?.repo.trim() || '';
  const authors = [...new Set(group.sources.map(s => s.author.trim()).filter(Boolean))];
  const showAuthors = group.base_repo != null || group.sources.length > 1;
  /** @param {number} limit */
  function publishers(limit) {
    const visible = authors.slice(0, limit).join(', ');
    return authors.length > limit ? visible + ' +' + (authors.length - limit) : visible;
  }
  const counts = compactCount(group.total_downloads) + ' downloads · ' + compactCount(group.max_likes) + ' likes';
  const list = [showAuthors && authors.length > 0 && 'by ' + publishers(1), counts, first?.gated && 'Gated'];
  const detail = [repo, (showAuthors || !repo) && authors.length > 0 && 'GGUF by ' + publishers(4)];
  const license = group.sources.find(s => s.license != null)?.license;
  return {repo, list:list.filter(Boolean).join(' · '), detail:detail.filter(Boolean).join(' · '),
    stats:[counts,license].filter(Boolean).join(' · ')};
}

/** @param {import('./types').Model} model */
export function rank(model) {
  const variants = model.variants;
  if (variants.some(v => v.download.state === 'downloading')) return 0;
  if (variants.some(v => v.download.state === 'paused')) return 1;
  if (variants.some(v => v.download.state === 'downloaded' && v.active)) return 2;
  if (variants.some(v => v.download.state === 'downloaded')) return 3;
  if (variants.some(v => v.download.state === 'failed')) return 4;
  return 5;
}
