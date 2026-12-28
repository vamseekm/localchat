// Display formatting shared by the local weights strip and Hugging Face repository table.
const KB = 1024;
const MB = KB * KB;
const GB = KB * MB;
const DAY_MS = 86_400_000;
const integer = new Intl.NumberFormat('en-US', {
  useGrouping: false, maximumFractionDigits: 0, roundingMode: 'halfEven'
});
const decimal = new Intl.NumberFormat('en-US', {
  useGrouping: false, minimumFractionDigits: 1, maximumFractionDigits: 1, roundingMode: 'halfEven'
});
const fullDateFmt = new Intl.DateTimeFormat('en-US', {
  month: 'short', day: 'numeric', year: 'numeric', timeZone: 'UTC'
});
const monthYearFmt = new Intl.DateTimeFormat('en-US', {
  month: 'short', year: 'numeric', timeZone: 'UTC'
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
  return Math.floor(minutes / 60) + 'h ' + String(minutes % 60).padStart(2, '0') + 'm left';
}

/**
 * @param {Extract<import('./types').Transfer, {state:'downloading'|'paused'|'queued'}>} transfer
 * @param {number} fallback
 */
export function transferProgress(transfer, fallback) {
  const total = transfer.total_bytes ?? fallback;
  const done = transfer.downloaded_bytes;
  const ratio = total ? Math.fround(Math.min(done / total, 1)) : 0;
  const percent = Math.round(Math.fround(ratio * 100));
  const amount = bytes(done) + ' / ' + bytes(total) + ' · ' + percent + '%';
  if (transfer.state === 'paused') return { ratio, amount, status: 'Paused' };
  if (transfer.state === 'queued') return { ratio, amount, status: 'Queued #' + transfer.position };

  const rate = transfer.bytes_per_sec;
  const speed = rate >= MB ? decimal.format(rate / MB) + ' MB/s' : bytes(rate) + '/s';
  const status = [speed, timeLeft(total - done, rate)].filter(Boolean).join(' · ');
  return { ratio, amount, status };
}

/** @param {number} count */
export function compactCount(count) {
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

/**
 * Format an ISO-8601 publish timestamp into a scannable age label and exact calendar date.
 * @param {string | null | undefined} iso
 * @param {number} [nowMs]
 */
export function formatAge(iso, nowMs = Date.now()) {
  if (!iso) return null;
  const ts = Date.parse(iso);
  if (Number.isNaN(ts)) return null;
  const date = new Date(ts);
  const fullDate = fullDateFmt.format(date);
  const days = Math.max(0, Math.floor((nowMs - ts) / DAY_MS));
  if (days === 0) return { label: 'Today', fresh: true, fullDate };
  if (days < 30) return { label: days + 'd ago', fresh: true, fullDate };
  if (days < 365) return { label: Math.floor(days / 30) + 'mo ago', fresh: false, fullDate };
  return { label: monthYearFmt.format(date), fresh: false, fullDate };
}

/** @param {Pick<import('./types').HubRepo, 'parameters' | 'context_length'>} repo */
export function repoScale(repo) {
  return [
    repo.parameters,
    repo.context_length != null ? contextLength(repo.context_length) : null
  ].filter(Boolean).join(' · ');
}

const AUXILIARY_ROLE_LABELS = {
  draft: 'Draft',
  vision: 'Vision',
  calibration: 'Calibration',
  adapter: 'Adapter'
};

/** @param {import('./types').AuxiliaryRole} role */
export function auxiliaryRoleLabel(role) {
  return AUXILIARY_ROLE_LABELS[role] ?? role;
}

/** @param {string} repo */
export function repoAuthor(repo) {
  const slash = repo.indexOf('/');
  return slash > 0 ? repo.slice(0, slash) : repo;
}

/**
 * Format the compact inline metadata for a local strip row (`Q4_K_M · unsloth`, `Q4_K_M · Local`,
 * or `Q4_K · 3 shards · Local`).
 * @param {Pick<import('./types').Variant, 'source' | 'quantization' | 'repo' | 'files'>} variant
 */
export function localRowMeta(variant) {
  if (variant.source === 'local') {
    const shards = variant.files.length > 1 ? `${variant.files.length} shards` : '';
    return [variant.quantization.trim(), shards, 'Local'].filter(Boolean).join(' · ');
  }
  const author = repoAuthor(variant.repo.trim());
  return [variant.quantization.trim(), author].filter(Boolean).join(' · ');
}

/** @param {import('./types').Variant} variant */
export function variantRank(variant) {
  if (variant.download.state === 'downloading') return 0;
  if (variant.download.state === 'queued') return 1;
  if (variant.download.state === 'paused') return 2;
  if (variant.download.state === 'downloaded' && variant.active) return 3;
  if (variant.download.state === 'downloaded') return 4;
  if (variant.download.state === 'failed') return 5;
  if (variant.download.state === 'missing') return 6;
  return 7;
}

/** @param {number} value */
function formatTotalMemory(value) {
  if (value < GB) return bytes(value);
  const gb = value / GB;
  return Math.abs(gb - Math.round(gb)) < 0.05 ? Math.round(gb) + ' GB' : decimal.format(gb) + ' GB';
}

/**
 * Format detected host memory into a compact, self-explanatory Weights header ceiling.
 * @param {import('./types').HostMemory | null | undefined} host
 */
export function formatHostMemory(host) {
  if (!host || host.usable_bytes <= 0 || host.total_ram_bytes <= 0) return '';
  const total = formatTotalMemory(host.total_ram_bytes);
  if (host.kind === 'unified') return bytes(host.usable_bytes) + ' usable · ' + total + ' unified';
  if (host.kind === 'discrete_gpu') {
    const vram = host.gpu_memory_bytes ?? host.usable_bytes;
    return bytes(vram) + ' VRAM · ' + total + ' RAM';
  }
  return bytes(host.usable_bytes) + ' usable · ' + total + ' RAM';
}

const FIT_LEVEL_LABELS = {
  fits: 'Fits',
  tight: 'Tight',
  too_large: 'Too large'
};

/** @param {import('./types').MemoryFit | null | undefined} fit */
export function fitLabel(fit) {
  if (!fit) return '';
  return FIT_LEVEL_LABELS[fit.level] ?? '';
}

/**
 * Build a plain-English, visibly additive memory footprint breakdown for tooltips and screen readers.
 * @param {import('./types').MemoryFit | null | undefined} fit
 * @param {import('./types').HostMemory | null | undefined} [host]
 */
export function fitSummary(fit, host = null) {
  if (!fit) return '';
  const weightsText = bytes(fit.weights_bytes);
  const estText = bytes(fit.estimated_bytes);
  // Keep displayed GB components visibly additive to the tenth of a GB when all three are in GB.
  const kvText =
    fit.weights_bytes >= GB && fit.kv_overhead_bytes >= GB && fit.estimated_bytes >= GB
      ? decimal.format(
          Math.max(0, Number(decimal.format(fit.estimated_bytes / GB)) - Number(decimal.format(fit.weights_bytes / GB)))
        ) + ' GB'
      : bytes(fit.kv_overhead_bytes);

  const equation = `${weightsText} weights + ${kvText} KV & runtime = ${estText}`;
  const budgetText = bytes(fit.budget_bytes);
  if (host?.kind === 'discrete_gpu') {
    if (fit.level === 'tight' && fit.estimated_bytes > fit.budget_bytes) {
      return `${equation} (exceeds ${budgetText} VRAM; spills to RAM)`;
    }
    return `${equation} of ${budgetText} VRAM`;
  }
  return `${equation} of ${budgetText} usable`;
}
