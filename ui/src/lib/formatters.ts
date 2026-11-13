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
