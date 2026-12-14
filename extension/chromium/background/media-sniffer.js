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

  // Note: .m4a is intentionally NOT listed here so standalone M4A audio files are never suppressed.
  var CHUNK_PATTERNS = [
    /\.ts(\?|$)/i,
    /\.m4s(\?|$)/i,
    /seg-\d+/i,
    /fragment-\d+/i,
    /chunk-\d+/i,
    /slice-\d+/i,
  ];

  var SIGNED_CDN_PARAMS = [
    'signature',
    'sig',
    'x-amz-signature',
    'policy',
    'token',
    'hmac',
    'hdnts',
    'hash',
    'key-pair-id',
    'auth',
  ];

  function safeDecodeURIComponent(str) {
    if (typeof str !== 'string') return '';
    try {
      return decodeURIComponent(str);
    } catch (e) {
      return str;
    }
  }

  function matchesDomain(host, domain) {
    if (!host || !domain) return false;
    var h = host.toLowerCase();
    var d = domain.toLowerCase();
    return h === d || h.endsWith('.' + d);
  }

  function hasSignedCdnParams(searchParams) {
    if (!searchParams) return false;
    var keys = [];
    searchParams.forEach(function (_v, k) {
      keys.push(k.toLowerCase());
    });
    for (var i = 0; i < keys.length; i++) {
      if (SIGNED_CDN_PARAMS.indexOf(keys[i]) !== -1) {
        return true;
      }
    }
    return false;
  }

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
      if (matchesDomain(host, 'googlevideo.com') || pathname.includes('/videoplayback')) {
        var id = parsed.searchParams.get('id') || '';
        var itag = parsed.searchParams.get('itag') || '';
        if (id && itag) {
          return host + pathname + '?id=' + id + '&itag=' + itag;
        }
      }

      // Generic adaptive stream chunks / range queries:
      // Strip common byte-range, sequence and chunk query parameters for dedupe key only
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
   * Strips byte-range and sequence query parameters from adaptive stream chunk URLs
   * so that downloading the URL fetches the full stream rather than a slice.
   * Preserves signed CDN URLs (CloudFront/S3/Akamai/etc.) intact so HMAC signatures never break;
   * YouTube `googlevideo.com/videoplayback` safely drops unsigned range/rn/rbuf/sq params.
   */
  function stripRangeParams(url) {
    if (!url || typeof url !== 'string') return '';
    try {
      var parsed = new URL(url);
      var host = parsed.hostname.toLowerCase();
      var pathname = parsed.pathname.toLowerCase();
      var searchParams = new URLSearchParams(parsed.search);
      var isGoogleVideo =
        matchesDomain(host, 'googlevideo.com') || pathname.includes('/videoplayback');

      if (!isGoogleVideo && hasSignedCdnParams(searchParams)) {
        return url;
      }

      var paramsToStrip = isGoogleVideo
        ? ['range', 'rn', 'rbuf', 'sq']
        : ['range', 'rn', 'rbuf', 'sq', 'chunk', 'seg', 'segment', 'part'];
      var stripped = false;
      for (var i = 0; i < paramsToStrip.length; i++) {
        if (searchParams.has(paramsToStrip[i])) {
          searchParams.delete(paramsToStrip[i]);
          stripped = true;
        }
      }
      if (stripped) {
        var cleanQuery = searchParams.toString();
        return parsed.origin + parsed.pathname + (cleanQuery ? '?' + cleanQuery : '');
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
    var searchParams = null;
    try {
      var parsed = new URL(url);
      if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') {
        return false;
      }
      pathname = parsed.pathname.toLowerCase();
      searchParams = parsed.searchParams;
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

    // 2. Check adaptive streaming query parameter (e.g. YouTube googlevideo.com with mime=video/mp4 or itag=...)
    if (searchParams) {
      if (searchParams.has('mime')) {
        var mimeParam = searchParams.get('mime');
        if (mimeParam) {
          var cleanMime = safeDecodeURIComponent(mimeParam).trim().toLowerCase();
          if (cleanMime.startsWith('video/') || cleanMime.startsWith('audio/')) {
            return true;
          }
        }
      }

      // Check YouTube videoplayback stream even when mime is absent or Content-Type is absent/octet-stream
      if (searchParams.has('itag')) {
        var host = '';
        try {
          host = new URL(url).hostname.toLowerCase();
        } catch (e) {}
        if (matchesDomain(host, 'googlevideo.com') || pathname.includes('/videoplayback')) {
          return true;
        }
      }
    }

    // 3. Check URL extension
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
   * Infers the most appropriate filename extension from Content-Type, URL pathname, or mediaType.
   */
  function inferExtensionFromMedia(url, contentType, mediaType) {
    var ct = (contentType || '').split(';')[0].trim().toLowerCase();
    if (ct === 'video/webm' || ct === 'audio/webm') return '.webm';
    if (ct === 'video/x-matroska') return '.mkv';
    if (ct === 'video/quicktime') return '.mov';
    if (ct === 'audio/mpeg') return '.mp3';
    if (ct === 'audio/mp4' || ct === 'audio/x-m4a') return '.m4a';
    if (ct === 'audio/aac') return '.aac';
    if (ct === 'audio/flac') return '.flac';
    if (ct === 'audio/ogg' || ct === 'video/ogg') return '.ogg';
    if (ct === 'audio/wav' || ct === 'audio/x-wav') return '.wav';
    if (ct === 'video/mp4') return '.mp4';

    if (url) {
      try {
        var parsed = new URL(url);
        var mimeParam = parsed.searchParams.get('mime');
        if (mimeParam) {
          var dec = safeDecodeURIComponent(mimeParam).toLowerCase();
          if (dec.indexOf('webm') !== -1) return '.webm';
          if (dec.indexOf('audio/mp4') !== -1 || dec.indexOf('m4a') !== -1) return '.m4a';
          if (dec.indexOf('mp4') !== -1) return '.mp4';
        }
        var p = parsed.pathname.toLowerCase();
        var known = ['.webm', '.mkv', '.mov', '.avi', '.flv', '.mp3', '.m4a', '.aac', '.flac', '.ogg', '.wav', '.mp4'];
        for (var i = 0; i < known.length; i++) {
          if (p.endsWith(known[i])) return known[i];
        }
      } catch (e) {}
    }

    if (mediaType === 'hls' || mediaType === 'dash' || mediaType === 'ytdlp') {
      return '.mp4';
    }
    return '.mp4';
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

    var cleanUrl = stripRangeParams(item.url);
    var itemTitle = item.title || item.filename;
    if (!itemTitle || itemTitle === 'Detected Video') {
      try {
        var parsedUrl = new URL(item.url);
        var mime = parsedUrl.searchParams.get('mime') || '';
        var itag = parsedUrl.searchParams.get('itag') || '';
        if (mime) {
          var decodedMime = safeDecodeURIComponent(mime);
          var label = 'Video Stream';
          if (decodedMime.includes('video/mp4')) label = 'Video (MP4)';
          else if (decodedMime.includes('video/webm')) label = 'Video (WebM)';
          else if (decodedMime.includes('audio/mp4') || decodedMime.includes('audio/m4a')) label = 'Audio (MP4)';
          else if (decodedMime.includes('audio/webm')) label = 'Audio (WebM)';
          else if (decodedMime.startsWith('audio/')) label = 'Audio Stream';
          if (itag) label += ' [itag ' + itag + ']';
          itemTitle = label;
        } else if (itag) {
          itemTitle = 'YouTube Stream [itag ' + itag + ']';
        }
      } catch (e) {}
    }

    var newItem = {
      id: 'media_' + Date.now() + '_' + Math.random().toString(36).slice(2, 7),
      url: cleanUrl,
      dedupeKey: dedupeKey,
      title: itemTitle || 'Detected Video',
      mediaType: mediaType,
      contentType: item.contentType,
      size: typeof item.size === 'number' && item.size > 0 ? item.size : undefined,
      timestamp: Date.now(),
    };

    var MAX_TAB_MEDIA_ITEMS = 50;
    while (list.length >= MAX_TAB_MEDIA_ITEMS) {
      list.shift();
    }
    list.push(newItem);
    return true;
  };

  /**
   * Resolves the downloadable media target for a video element, preventing blob: URL leaks.
   * If on a yt-dlp supported video site (YouTube, Vimeo, Twitch, etc.), routes the page URL
   * directly with mediaType 'ytdlp' so the user gets full format selection and audio/video merging.
   * If video source is a blob: or MSE player on other sites, queries sniffed tab streams.
   * NEVER returns a raw HTML page URL fallback when no media stream is sniffed.
   */
  function isYtdlpSupportedPage(url) {
    if (!url || typeof url !== 'string') return false;
    try {
      var parsed = new URL(url);
      var h = parsed.hostname.toLowerCase();
      return (
        matchesDomain(h, 'youtube.com') ||
        matchesDomain(h, 'youtu.be') ||
        matchesDomain(h, 'vimeo.com') ||
        matchesDomain(h, 'twitch.tv') ||
        matchesDomain(h, 'tiktok.com') ||
        matchesDomain(h, 'twitter.com') ||
        matchesDomain(h, 'x.com') ||
        matchesDomain(h, 'dailymotion.com')
      );
    } catch (e) {
      return false;
    }
  }

  function resolveMediaTargetForVideo(videoInfo, sniffedStreams, pageUrl) {
    if (!sniffedStreams) sniffedStreams = [];

    // 0. If on a yt-dlp supported video site (YouTube, Vimeo, Twitch, etc.),
    // return pageUrl with mediaType 'ytdlp' so yt-dlp performs full stream probing
    // and quality selection with audio/video merge
    if (pageUrl && isYtdlpSupportedPage(pageUrl)) {
      return {
        url: pageUrl,
        mediaType: 'ytdlp',
        source: 'ytdlp_page',
      };
    }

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

    // 3. No stream sniffed yet -> NEVER download raw HTML watch pages!
    return {
      url: '',
      mediaType: 'none',
      source: 'none',
      error: 'no_stream_detected',
    };
  }

  /**
   * Handles tab update event, clearing media ONLY on top-level URL navigation to a different page.
   * Does NOT clear media on status: 'loading' without top-level URL change.
   * Returns true if tab media was cleared.
   */
  function handleTabUpdated(mediaRegistry, tabUrls, tabId, changeInfo) {
    if (!changeInfo) return false;

    // Only inspect top-frame URL changes
    if (changeInfo.url) {
      var oldUrl = tabUrls && tabUrls.get ? (tabUrls.get(tabId) || '') : '';
      var stripHash = function (u) {
        if (!u) return '';
        try {
          var p = new URL(u);
          return p.origin + p.pathname + p.search;
        } catch (e) {
          return u.split('#')[0];
        }
      };
      var cleanOld = stripHash(oldUrl);
      var cleanNew = stripHash(changeInfo.url);
      if (tabUrls && tabUrls.set) {
        tabUrls.set(tabId, changeInfo.url);
      }

      if (cleanOld && cleanNew && cleanOld !== cleanNew) {
        if (mediaRegistry) {
          console.debug('[Fluxa Sniffer] Navigation: Top-frame URL changed from', cleanOld, 'to', cleanNew, '- clearing tab media for tab', tabId);
          mediaRegistry.clearTab(tabId);
          return true;
        }
      }
      return false;
    }

    // status: 'loading' without URL change -> MUST NOT clear media
    if (changeInfo.status === 'loading') {
      console.debug('[Fluxa Sniffer] Tab status loading without top-frame URL change; preserving tab media for tab', tabId);
    }
    return false;
  }

  /**
   * Sanitizes captured video title for safe filesystem and IPC usage:
   * Strips control characters, newlines, illegal Windows filename characters,
   * collapses double dots (path traversal prevention), trims edges, and caps total filename <= 120 chars.
   */
  function sanitizeCapturedFilename(title, defaultExt) {
    var ext = typeof defaultExt === 'string' ? defaultExt : '.mp4';
    if (!title || typeof title !== 'string') return undefined;

    var clean = title.replace(/[\x00-\x1f\x7f\r\n]+/g, ' ');
    clean = clean.replace(/[\\/:*?"<>|]/g, '_');
    clean = clean.replace(/\.{2,}/g, '_');
    clean = clean.replace(/\s+/g, ' ').replace(/^[\s._]+|[\s._]+$/g, '');
    if (!clean) return undefined;

    var maxBaseLen = 120 - ext.length;
    if (clean.length > maxBaseLen) {
      clean = clean.slice(0, maxBaseLen).replace(/[\s._]+$/, '');
    }
    return clean + ext;
  }

  var api = {
    MEDIA_EXTENSIONS: MEDIA_EXTENSIONS,
    CHUNK_PATTERNS: CHUNK_PATTERNS,
    normalizeMediaDedupeKey: normalizeMediaDedupeKey,
    stripRangeParams: stripRangeParams,
    isMediaRequest: isMediaRequest,
    classifyMediaType: classifyMediaType,
    inferExtensionFromMedia: inferExtensionFromMedia,
    TabMediaRegistry: TabMediaRegistry,
    resolveMediaTargetForVideo: resolveMediaTargetForVideo,
    isYtdlpSupportedPage: isYtdlpSupportedPage,
    handleTabUpdated: handleTabUpdated,
    sanitizeCapturedFilename: sanitizeCapturedFilename,
  };

  root.FluxaMediaSniffer = api;

  if (typeof module !== 'undefined' && module.exports) {
    module.exports = api;
    module.exports.default = api;
    Object.assign(module.exports, api);
  }
})(typeof globalThis !== 'undefined' ? globalThis : this);
