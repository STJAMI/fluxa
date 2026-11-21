/**
 * Media Sniffer & Stream Detection Engine for Fluxa WebExtension
 */

const MEDIA_EXTENSIONS = [
  '.mp4', '.m4v', '.webm', '.mkv', '.avi', '.mov', '.flv',
  '.m3u8', '.mpd',
  '.mp3', '.flac', '.wav', '.ogg', '.m4a', '.aac',
];

const CHUNK_PATTERNS = [
  /\.ts(\?|$)/i,
  /\.m4s(\?|$)/i,
  /\.m4a(\?|$)/i,
  /seg-\d+/i,
  /fragment-\d+/i,
  /chunk-\d+/i,
  /slice-\d+/i,
];

/**
 * Checks whether a request URL or Content-Type header represents a downloadable media item or streaming manifest.
 */
export function isMediaRequest(url, contentType) {
  if (!url) return false;

  let pathname = '';
  try {
    pathname = new URL(url).pathname.toLowerCase();
  } catch {
    pathname = url.toLowerCase();
  }

  // 1. Check Content-Type header
  if (contentType) {
    const cleanType = contentType.trim().toLowerCase();
    if (
      cleanType.startsWith('video/') ||
      cleanType.startsWith('audio/') ||
      cleanType.includes('application/vnd.apple.mpegurl') ||
      cleanType.includes('application/x-mpegurl') ||
      cleanType.includes('application/dash+xml')
    ) {
      return true;
    }
  }

  // 2. Check URL extension
  for (const ext of MEDIA_EXTENSIONS) {
    if (pathname.endsWith(ext) || pathname.includes(ext + '?') || pathname.includes(ext + '&')) {
      return true;
    }
  }

  return false;
}

/**
 * Classifies media into 'hls', 'dash', or 'direct'.
 */
export function classifyMediaType(url, contentType) {
  const lowerUrl = (url || '').toLowerCase();
  const lowerType = (contentType || '').toLowerCase();

  if (
    lowerUrl.includes('.m3u8') ||
    lowerType.includes('application/vnd.apple.mpegurl') ||
    lowerType.includes('application/x-mpegurl')
  ) {
    return 'hls';
  }

  if (
    lowerUrl.includes('.mpd') ||
    lowerType.includes('application/dash+xml')
  ) {
    return 'dash';
  }

  return 'direct';
}

/**
 * TabMediaRegistry stores detected media per tab, deduplicating and suppressing raw chunks.
 */
export class TabMediaRegistry {
  constructor() {
    this.tabs = new Map(); // tabId -> Array of MediaItem
  }

  getTabMedia(tabId) {
    return this.tabs.get(tabId) || [];
  }

  clearTab(tabId) {
    this.tabs.delete(tabId);
  }

  addMedia(tabId, item) {
    if (!tabId || !item || !item.url) return false;

    let list = this.tabs.get(tabId);
    if (!list) {
      list = [];
      this.tabs.set(tabId, list);
    }

    // 1. Deduplicate by exact URL
    if (list.some(m => m.url === item.url)) {
      return false;
    }

    const mediaType = item.mediaType || classifyMediaType(item.url, item.contentType);

    // 2. Check if this is a raw stream chunk (.ts, .m4s)
    const isChunk = CHUNK_PATTERNS.some(p => p.test(item.url));
    const hasStreamManifest = list.some(m => m.mediaType === 'hls' || m.mediaType === 'dash');

    if (isChunk && hasStreamManifest) {
      // Suppress raw chunk when master stream is already detected
      return false;
    }

    // If adding a stream manifest (.m3u8 or .mpd), remove any previous raw chunks from this tab
    if (mediaType === 'hls' || mediaType === 'dash') {
      list = list.filter(m => !CHUNK_PATTERNS.some(p => p.test(m.url)));
      this.tabs.set(tabId, list);
    }

    const newItem = {
      id: 'media_' + Date.now() + '_' + Math.random().toString(36).slice(2, 7),
      url: item.url,
      title: item.title || item.filename || 'Detected Video',
      mediaType,
      contentType: item.contentType,
      size: item.size || undefined,
      timestamp: Date.now(),
    };

    list.push(newItem);
    return true;
  }
}

// Global attachment for WebExtension non-module execution
if (typeof window !== 'undefined') {
  window.FluxaMediaSniffer = {
    isMediaRequest,
    classifyMediaType,
    TabMediaRegistry,
  };
}
