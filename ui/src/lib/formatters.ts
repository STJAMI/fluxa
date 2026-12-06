export function formatBytes(bytes?: number | null, decimals = 1): string {
  if (bytes === undefined || bytes === null || !Number.isFinite(bytes) || bytes <= 0) {
    return '0 B';
  }
  const dm = decimals < 0 ? 0 : decimals;
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  if (bytes < 1048576) return `${parseFloat((bytes / 1024).toFixed(dm))} KB`;
  if (bytes < 1073741824) return `${parseFloat((bytes / 1048576).toFixed(dm))} MB`;
  if (bytes < 1099511627776) return `${parseFloat((bytes / 1073741824).toFixed(dm))} GB`;
  if (bytes < 1125899906842624) return `${parseFloat((bytes / 1099511627776).toFixed(dm))} TB`;
  return `${parseFloat((bytes / 1125899906842624).toFixed(dm))} PB`;
}

export function formatSpeed(bps?: number | null): string {
  if (!bps || !Number.isFinite(bps) || bps <= 0) return '0 B/s';
  return `${formatBytes(bps)}/s`;
}

export function formatEta(seconds?: number | null): string {
  if (seconds === undefined || seconds === null || !Number.isFinite(seconds) || seconds <= 0) {
    return '--';
  }
  const totalSecs = Math.ceil(seconds);
  if (totalSecs < 60) {
    return `${totalSecs}s`;
  }
  const totalMins = Math.floor(totalSecs / 60);
  const remainingSecs = totalSecs % 60;
  if (totalMins < 60) {
    return `${totalMins}m ${remainingSecs}s`;
  }
  const totalHours = Math.floor(totalMins / 60);
  const remainingMins = totalMins % 60;
  if (totalHours < 24) {
    return `${totalHours}h ${remainingMins}m`;
  }
  const days = Math.floor(totalHours / 24);
  const remainingHours = totalHours % 24;
  return `${days}d ${remainingHours}h`;
}

export function formatPercent(downloaded: number, total?: number | null): number {
  if (!Number.isFinite(downloaded) || !total || !Number.isFinite(total) || total <= 0 || downloaded <= 0) {
    return 0;
  }
  if (downloaded >= total) return 100;
  const pct = (downloaded / total) * 100;
  // Never round up to 100% while bytes are still remaining
  return Math.min(99.9, Math.max(0, Math.round(pct * 10) / 10));
}

export function formatDate(timestampMs: number): string {
  if (!timestampMs || !Number.isFinite(timestampMs)) return '--';
  // Handle both Unix seconds (Rust backend) and milliseconds (mock/JS)
  const ms = timestampMs < 1e12 ? timestampMs * 1000 : timestampMs;
  const date = new Date(ms);
  return date.toLocaleDateString(undefined, {
    month: 'short',
    day: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  });
}

export function joinDownloadPath(dir: string, fileName: string): string {
  const cleanDir = (dir || '').replace(/[\\/]+$/, '');
  const cleanName = (fileName || '').replace(/^[\\/]+/, '');
  if (!cleanDir) return cleanName;
  if (!cleanName) return cleanDir;
  const sep = cleanDir.includes('\\') || /^[A-Za-z]:/.test(cleanDir) ? '\\' : '/';
  return `${cleanDir}${sep}${cleanName}`;
}

export function formatErrorMessage(rawError?: string | null): string {
  if (!rawError || !rawError.trim()) return '';
  const lower = rawError.toLowerCase();

  // Structured Fluxa decision/state prefixes
  if (lower.includes('partial_file_missing')) {
    return 'Partial file missing — restart download';
  }
  if (lower.includes('file_conflict')) {
    return 'File already exists — choose Rename, Overwrite, or Skip';
  }

  // TLS / Certificate errors (word boundaries prevent false positives on filenames like "concert.mp4")
  if (
    lower.includes('certificate') ||
    /\bcert\b/.test(lower) ||
    lower.includes('unknownissuer') ||
    lower.includes('ssl routines') ||
    /\btls\b/.test(lower) ||
    /\bpkix\b/.test(lower)
  ) {
    return 'Certificate not valid for this host';
  }

  // DNS / Name resolution errors
  if (
    /\bdns\b/.test(lower) ||
    lower.includes('lookup address') ||
    lower.includes('getaddrinfo') ||
    lower.includes('name not resolved') ||
    lower.includes('enotfound') ||
    lower.includes('no such host') ||
    lower.includes('could not resolve')
  ) {
    return 'Server address could not be found';
  }

  // Specific HTTP status codes checked BEFORE generic "timeout" so HTTP 504 maps accurately
  if (/\b504\b/.test(lower) || lower.includes('gateway timeout')) {
    return 'Gateway timeout (504)';
  }
  if (/\b502\b/.test(lower) || lower.includes('bad gateway')) {
    return 'Bad gateway (502)';
  }
  if (/\b503\b/.test(lower) || lower.includes('service unavailable')) {
    return 'Service unavailable (503)';
  }
  if (/\b500\b/.test(lower) || lower.includes('internal server error')) {
    return 'Server error (500)';
  }
  if (/\b403\b/.test(lower) || lower.includes('forbidden')) {
    return 'Access forbidden (403)';
  }
  if (/\b410\b/.test(lower) || /\bgone\b/.test(lower) || lower.includes('link expired')) {
    return 'Download link expired (410)';
  }
  if (/\b404\b/.test(lower) || lower.includes('not found')) {
    return 'File not found on server (404)';
  }
  if (/\b401\b/.test(lower) || lower.includes('unauthorized')) {
    return 'Authentication required (401)';
  }
  if (
    /\b429\b/.test(lower) ||
    lower.includes('too many requests') ||
    lower.includes('rate limit')
  ) {
    return 'Too many requests (429)';
  }

  // TCP connect error / ConnectionRefused (Windows 10061)
  if (
    lower.includes('tcp connect error') ||
    lower.includes('connectionrefused') ||
    /\b10061\b/.test(lower)
  ) {
    return 'Could not connect to server';
  }

  // Connection timeout
  if (
    lower.includes('timed out') ||
    lower.includes('timeout') ||
    lower.includes('deadline has elapsed') ||
    lower.includes('etimedout')
  ) {
    return 'Connection timed out';
  }

  // Connection refused / reset
  if (lower.includes('connection refused') || lower.includes('econnrefused')) {
    return 'Connection refused by server';
  }
  if (
    lower.includes('connection reset') ||
    lower.includes('econnreset') ||
    lower.includes('reset by peer')
  ) {
    return 'Connection reset by server';
  }

  // Disk / Storage
  if (
    lower.includes('not enough space') ||
    lower.includes('no space left') ||
    lower.includes('disk full') ||
    lower.includes('enospc') ||
    lower.includes('os error 112')
  ) {
    return 'Disk space full';
  }

  // Permission / Filesystem
  if (
    lower.includes('permission denied') ||
    lower.includes('access is denied') ||
    lower.includes('eperm') ||
    lower.includes('eacces') ||
    lower.includes('os error 5')
  ) {
    return 'Permission denied writing file';
  }
  if (
    lower.includes('used by another process') ||
    lower.includes('sharing violation') ||
    lower.includes('file locked')
  ) {
    return 'File is locked by another process';
  }

  // Integrity / Checksum
  if (
    lower.includes('checksum') ||
    lower.includes('hash mismatch') ||
    lower.includes('integrity')
  ) {
    return 'Integrity check failed';
  }

  // Clean fallback
  const lines = rawError.split(/\r?\n/).map((l) => l.trim()).filter(Boolean);
  const candidate = lines[lines.length - 1] || rawError.trim();
  if (candidate.length > 50) {
    return `${candidate.slice(0, 47)}...`;
  }
  return candidate;
}
