export function formatBytes(bytes?: number | null, decimals = 1): string {
  if (bytes === undefined || bytes === null || isNaN(bytes) || bytes <= 0) {
    return '0 B';
  }
  const dm = decimals < 0 ? 0 : decimals;
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1048576) return `${parseFloat((bytes / 1024).toFixed(dm))} KB`;
  if (bytes < 1073741824) return `${parseFloat((bytes / 1048576).toFixed(dm))} MB`;
  if (bytes < 1099511627776) return `${parseFloat((bytes / 1073741824).toFixed(dm))} GB`;
  if (bytes < 1125899906842624) return `${parseFloat((bytes / 1099511627776).toFixed(dm))} TB`;
  return `${parseFloat((bytes / 1125899906842624).toFixed(dm))} PB`;
}

export function formatSpeed(bps?: number | null): string {
  if (!bps || bps <= 0) return '0 B/s';
  return `${formatBytes(bps)}/s`;
}

export function formatEta(seconds?: number | null): string {
  if (seconds === undefined || seconds === null || seconds <= 0 || !isFinite(seconds)) {
    return '--';
  }
  if (seconds < 60) {
    return `${Math.round(seconds)}s`;
  }
  const minutes = Math.floor(seconds / 60);
  const remainingSecs = Math.round(seconds % 60);
  if (minutes < 60) {
    return `${minutes}m ${remainingSecs}s`;
  }
  const hours = Math.floor(minutes / 60);
  const remainingMins = minutes % 60;
  if (hours < 24) {
    return `${hours}h ${remainingMins}m`;
  }
  const days = Math.floor(hours / 24);
  const remainingHours = hours % 24;
  return `${days}d ${remainingHours}h`;
}

export function formatPercent(downloaded: number, total?: number | null): number {
  if (!total || total <= 0) return 0;
  const pct = (downloaded / total) * 100;
  return Math.min(100, Math.max(0, Math.round(pct * 10) / 10));
}

export function formatDate(timestampMs: number): string {
  if (!timestampMs) return '--';
  const date = new Date(timestampMs);
  return date.toLocaleDateString(undefined, {
    month: 'short',
    day: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  });
}

export function formatErrorMessage(rawError?: string | null): string {
  if (!rawError || !rawError.trim()) return '';
  const lower = rawError.toLowerCase();

  // TLS / Certificate errors
  if (
    lower.includes('certificate') ||
    lower.includes('cert') ||
    lower.includes('unknownissuer') ||
    lower.includes('ssl routines') ||
    lower.includes('tls') ||
    lower.includes('pkix')
  ) {
    return 'Certificate not valid for this host';
  }

  // DNS / Name resolution errors
  if (
    lower.includes('dns') ||
    lower.includes('lookup address') ||
    lower.includes('getaddrinfo') ||
    lower.includes('name not resolved') ||
    lower.includes('enotfound') ||
    lower.includes('no such host') ||
    lower.includes('could not resolve')
  ) {
    return 'Server address could not be found';
  }

  // TCP connect error / ConnectionRefused (Windows 10061)
  if (
    lower.includes('tcp connect error') ||
    lower.includes('connectionrefused') ||
    lower.includes('10061')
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

  // Specific HTTP status codes
  if (lower.includes('403') || lower.includes('forbidden')) {
    return 'Access forbidden (403)';
  }
  if (lower.includes('410') || lower.includes('gone') || lower.includes('expired')) {
    return 'Download link expired (410)';
  }
  if (lower.includes('404') || lower.includes('not found')) {
    return 'File not found on server (404)';
  }
  if (lower.includes('401') || lower.includes('unauthorized')) {
    return 'Authentication required (401)';
  }
  if (
    lower.includes('429') ||
    lower.includes('too many requests') ||
    lower.includes('rate limit')
  ) {
    return 'Too many requests (429)';
  }
  if (lower.includes('502') || lower.includes('bad gateway')) {
    return 'Bad gateway (502)';
  }
  if (lower.includes('503') || lower.includes('service unavailable')) {
    return 'Service unavailable (503)';
  }
  if (lower.includes('504') || lower.includes('gateway timeout')) {
    return 'Gateway timeout (504)';
  }
  if (lower.includes('500') || lower.includes('internal server error')) {
    return 'Server error (500)';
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
