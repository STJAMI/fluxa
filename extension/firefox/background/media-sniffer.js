/**
 * Media Sniffer & Stream Detection Engine for Fluxa WebExtension
 * Classic UMD/IIFE script with zero top-level export/import syntax.
 */
(function (root) {
  'use strict';

  var MEDIA_EXTENSIONS = [
    '.mp4', '.m4v', '.webm', '.mkv', '.avi', '.mov', '.flv',
    '.m3u8', '.mpd',
    '.mp3', '.flac', '.wav', '.ogg', '.m4a', '.aac',
  ];

  var CHUNK_PATTERNS = [
    /\.ts(\?|$)/i,
    /\.m4s(\?|$)/i,
    /\.m4a(\?|$)/i,
    /seg-\d+/i,
    /fragment-\d+/i,
    /chunk-\d+/i,
    /slice-\d+/i,
  ];

  /**
   * Normalizes an adaptive streaming / range-chunk URL into a stable deduplication key.
   * e.g. YouTube googlevideo.com/videoplayback requests with identical id and itag
   * but varying &range=..., &rn=..., &rbuf=..., &sq=... are unified into a single stream entry.
   */
  function normalizeMediaDedupeKey(url) {
    if (!url || typeof url !== 'string') return '';
    try {
      var parsed = new URL(url);
      var host = parsed.hostname.toLowerCase();
      var pathname = parsed.pathname.toLowerCase();

      // YouTube videoplayback
      if (host.includes('googlevideo.com') || pathname.includes('/videoplayback')) {
        var id = parsed.searchParams.get('id') || '';
        var itag = parsed.searchParams.get('itag') || '';
        if (id && itag) {
          return host + pathname + '?id=' + id + '&itag=' + itag;
        }
      }

      // Generic adaptive stream chunks / range queries:
      // Strip common byte-range, sequence and chunk query parameters
      var paramsToStrip = ['range', 'rn', 'rbuf', 'sq', 'chunk', 'seg', 'segment', 'part', 'bytes'];
      var searchParams = new URLSearchParams(parsed.search);
      var hasStripped = false;
      for (var i = 0; i < paramsToStrip.length; i++) {
        if (searchParams.has(paramsToStrip[i])) {
          searchParams.delete(paramsToStrip[i]);
          hasStripped = true;
        }
      }
      if (hasStripped) {
        searchParams.sort();
        var cleanQuery = searchParams.toString();
        return host + pathname + (cleanQuery ? '?' + cleanQuery : '');
      }

      return url;
    } catch (e) {
      return url;
    }
  }

  /**
   * Checks whether a request URL or Content-Type header represents a downloadable media item or streaming manifest.
   */
  function isMediaRequest(url, contentType) {
    if (!url) return false;

    var pathname = '';
    try {
      pathname = new URL(url).pathname.toLowerCase();
    } catch (e) {
      pathname = url.toLowerCase();
    }

    // 1. Check Content-Type header
    if (contentType) {
      var cleanType = contentType.trim().toLowerCase();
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
    for (var i = 0; i < MEDIA_EXTENSIONS.length; i++) {
      var ext = MEDIA_EXTENSIONS[i];
      if (pathname.endsWith(ext) || pathname.indexOf(ext + '?') !== -1 || pathname.indexOf(ext + '&') !== -1) {
        return true;
      }
    }

    return false;
  }

  /**
   * Classifies media into 'hls', 'dash', or 'direct'.
   */
  function classifyMediaType(url, contentType) {
    var lowerUrl = (url || '').toLowerCase();
    var lowerType = (contentType || '').toLowerCase();

    if (
      lowerUrl.indexOf('.m3u8') !== -1 ||
      lowerType.indexOf('application/vnd.apple.mpegurl') !== -1 ||
      lowerType.indexOf('application/x-mpegurl') !== -1
    ) {
      return 'hls';
    }

    if (
      lowerUrl.indexOf('.mpd') !== -1 ||
      lowerType.indexOf('application/dash+xml') !== -1
    ) {
      return 'dash';
    }

    return 'direct';
  }

  /**
   * TabMediaRegistry stores detected media per tab, deduplicating and suppressing raw chunks.
   */
  function TabMediaRegistry() {
    this.tabs = new Map(); // tabId -> Array of MediaItem
  }

  TabMediaRegistry.prototype.getTabMedia = function (tabId) {
    return this.tabs.get(tabId) || [];
  };

  TabMediaRegistry.prototype.clearTab = function (tabId) {
    this.tabs.delete(tabId);
  };

  TabMediaRegistry.prototype.addMedia = function (tabId, item) {
    if (!tabId || !item || !item.url) return false;

    var list = this.tabs.get(tabId);
    if (!list) {
      list = [];
      this.tabs.set(tabId, list);
    }

    var dedupeKey = normalizeMediaDedupeKey(item.url);

    // 1. Deduplicate by exact URL or normalized dedupe key
    var alreadyExists = list.some(function (m) {
      return m.url === item.url || (m.dedupeKey && m.dedupeKey === dedupeKey);
    });
    if (alreadyExists) {
      return false;
    }

    var mediaType = item.mediaType || classifyMediaType(item.url, item.contentType);

    // 2. Check if this is a raw stream chunk (.ts, .m4s)
    var isChunk = CHUNK_PATTERNS.some(function (p) { return p.test(item.url); });
    var hasStreamManifest = list.some(function (m) { return m.mediaType === 'hls' || m.mediaType === 'dash'; });

    if (isChunk && hasStreamManifest) {
      // Suppress raw chunk when master stream is already detected
      return false;
    }

    // If adding a stream manifest (.m3u8 or .mpd), remove any previous raw chunks from this tab
    if (mediaType === 'hls' || mediaType === 'dash') {
      list = list.filter(function (m) {
        return !CHUNK_PATTERNS.some(function (p) { return p.test(m.url); });
      });
      this.tabs.set(tabId, list);
    }

    var newItem = {
      id: 'media_' + Date.now() + '_' + Math.random().toString(36).slice(2, 7),
      url: item.url,
      dedupeKey: dedupeKey,
      title: item.title || item.filename || 'Detected Video',
      mediaType: mediaType,
      contentType: item.contentType,
      size: item.size || undefined,
      timestamp: Date.now(),
    };

    list.push(newItem);
    return true;
  };

  /**
   * Resolves the downloadable media target for a video element, preventing blob: URL leaks.
   * If video source is a blob: or MSE player, queries sniffed tab streams or falls back to page URL.
   */
  function resolveMediaTargetForVideo(videoInfo, sniffedStreams, pageUrl) {
    if (!sniffedStreams) sniffedStreams = [];
    if (!pageUrl) pageUrl = '';

    var directSrc = (videoInfo && (videoInfo.src || videoInfo.currentSrc) || '').trim();

    // 1. Direct http(s) video stream on the element
    if (directSrc && !directSrc.startsWith('blob:') && (directSrc.startsWith('http://') || directSrc.startsWith('https://'))) {
      return {
        url: directSrc,
        mediaType: classifyMediaType(directSrc, videoInfo.contentType),
        source: 'element',
      };
    }

    // 2. Element uses blob: or has no direct src -> check sniffed streams for the tab
    if (Array.isArray(sniffedStreams) && sniffedStreams.length > 0) {
      // Prefer HLS or DASH manifests first
      var manifest = sniffedStreams.find(function (s) { return s.mediaType === 'hls' || s.mediaType === 'dash'; });
      if (manifest) {
        return {
          url: manifest.url,
          mediaType: manifest.mediaType,
          source: 'sniffed',
          contentType: manifest.contentType,
        };
      }

      // Next prefer direct video streams
      var directMedia = sniffedStreams.find(function (s) { return s.mediaType === 'direct'; });
      if (directMedia) {
        return {
          url: directMedia.url,
          mediaType: 'direct',
          source: 'sniffed',
          contentType: directMedia.contentType,
        };
      }

      // Fallback to first available stream
      var firstStream = sniffedStreams[0];
      return {
        url: firstStream.url,
        mediaType: firstStream.mediaType || 'direct',
        source: 'sniffed',
        contentType: firstStream.contentType,
      };
    }

    // 3. Fallback to page URL if only blob was present and no streams sniffed
    var cleanPageUrl = (pageUrl || '').trim();
    if (cleanPageUrl && (cleanPageUrl.startsWith('http://') || cleanPageUrl.startsWith('https://'))) {
      return {
        url: cleanPageUrl,
        mediaType: 'page_fallback',
        source: 'page',
      };
    }

    return {
      url: '',
      mediaType: 'unknown',
      source: 'none',
    };
  }

  var api = {
    MEDIA_EXTENSIONS: MEDIA_EXTENSIONS,
    CHUNK_PATTERNS: CHUNK_PATTERNS,
    normalizeMediaDedupeKey: normalizeMediaDedupeKey,
    isMediaRequest: isMediaRequest,
    classifyMediaType: classifyMediaType,
    TabMediaRegistry: TabMediaRegistry,
    resolveMediaTargetForVideo: resolveMediaTargetForVideo,
  };

  root.FluxaMediaSniffer = api;

  if (typeof module !== 'undefined' && module.exports) {
    module.exports = api;
    module.exports.default = api;
    Object.assign(module.exports, api);
  }
})(typeof globalThis !== 'undefined' ? globalThis : this);
