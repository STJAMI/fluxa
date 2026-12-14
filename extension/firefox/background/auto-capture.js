/**
 * Fluxa WebExtension Auto-Capture Logic
 * Classic UMD/IIFE script with zero top-level export/import syntax.
 */
(function (root) {
  'use strict';

  var DEFAULT_EXTENSIONS = [
    '.zip', '.rar', '.7z', '.tar', '.gz', '.bz2', '.xz',
    '.iso', '.img', '.bin',
    '.exe', '.msi', '.dmg', '.pkg', '.deb', '.rpm', '.apk',
    '.torrent',
    '.mp4', '.mkv', '.avi', '.mov', '.webm', '.flv',
    '.mp3', '.flac', '.wav',
    '.pdf'
  ];

  var DEFAULT_MIME_TYPES = [
    'application/octet-stream',
    'application/zip',
    'application/x-zip-compressed',
    'application/x-msdownload',
    'application/exe',
    'application/x-exe',
    'application/dos-exe',
    'vms/exe',
    'application/x-winexe',
    'application/msdos-windows',
    'application/x-msdos-program',
    'application/x-bittorrent',
    'application/pdf',
    'application/x-iso9660-image',
    'application/x-7z-compressed',
    'application/vnd.rar',
    'application/x-rar-compressed',
    'application/x-tar',
    'application/gzip',
    'application/x-gzip',
    'application/x-bzip2',
    'application/x-xz',
    'application/x-apple-diskimage',
    'application/x-debian-package',
    'application/x-redhat-package-manager',
    'application/vnd.android.package-archive',
  ];

  var DEFAULT_MIN_SIZE_BYTES = 1024 * 1024; // 1 MB

  /**
   * Checks whether a MIME type represents a downloadable/binary resource.
   */
  function isDownloadableMimeType(mime) {
    if (!mime || typeof mime !== 'string') return false;
    var clean = mime.trim().toLowerCase().split(';')[0];
    if (clean.startsWith('video/') || clean.startsWith('audio/')) {
      return true;
    }
    return DEFAULT_MIME_TYPES.indexOf(clean) !== -1;
  }

  /**
   * Checks whether a hostname matches any excluded domain in the list.
   * Supports exact domain match and subdomain matching (e.g. sub.example.com matches example.com).
   */
  function isDomainExcluded(hostname, excludedDomains) {
    if (!hostname || !excludedDomains || !Array.isArray(excludedDomains)) {
      return false;
    }
    var cleanHost = hostname.trim().toLowerCase().replace(/\.+$/, '');
    for (var i = 0; i < excludedDomains.length; i++) {
      var domain = excludedDomains[i];
      var cleanDomain = (domain || '').trim().toLowerCase().replace(/^\*\./, '').replace(/\.+$/, '');
      if (!cleanDomain) continue;
      if (cleanHost === cleanDomain || cleanHost.endsWith('.' + cleanDomain)) {
        return true;
      }
    }
    return false;
  }

  /**
   * Sanitizes a captured download filename basename (strips directory components,
   * `.part` suffix, control chars, illegal Windows characters, and `..` traversal).
   */
  function sanitizeDownloadFilename(rawFilename) {
    if (!rawFilename || typeof rawFilename !== 'string') return undefined;
    var base = rawFilename.split(/[\\/]/).pop() || '';
    if (base.toLowerCase().endsWith('.part')) {
      base = base.slice(0, -5);
    }
    base = base
      .replace(/[\x00-\x1f\x7f\r\n]+/g, ' ')
      .replace(/[\\/:*?"<>|]/g, '_')
      .replace(/\.{2,}/g, '_')
      .trim()
      .replace(/^[\s.]+|[\s.]+$/g, '');
    return base || undefined;
  }

  /**
   * Serializes an array of browser cookie objects into a standard `Cookie:` header string.
   */
  function serializeCookies(cookieList) {
    if (!cookieList || !Array.isArray(cookieList) || cookieList.length === 0) {
      return '';
    }
    return cookieList
      .filter(function (c) { return c && c.name && c.value !== undefined; })
      .map(function (c) { return c.name + '=' + c.value; })
      .join('; ');
  }

  function getEffectiveDownloadUrl(downloadItem) {
    if (!downloadItem) return '';
    if (typeof downloadItem.finalUrl === 'string' && downloadItem.finalUrl.trim()) {
      return downloadItem.finalUrl.trim();
    }
    return typeof downloadItem.url === 'string' ? downloadItem.url.trim() : '';
  }

  /**
   * Evaluates whether an incoming browser download item should be intercepted and forwarded to Fluxa.
   */
  function shouldCaptureDownload(downloadItem, options) {
    var effectiveUrl = getEffectiveDownloadUrl(downloadItem);
    if (!downloadItem || !effectiveUrl) {
      console.debug('[Fluxa AutoCapture] Skipped: missing downloadItem or url');
      return false;
    }

    // 1. Check if auto-capture is globally enabled
    if (options && options.enabled === false) {
      console.debug('[Fluxa AutoCapture] Skipped: auto-capture disabled in settings');
      return false;
    }

    // 2. Alt-key bypass check
    if (options && options.altKeyHeld) {
      console.debug('[Fluxa AutoCapture] Skipped: Alt-key held by user');
      return false;
    }

    // 3. Scheme check (only http, https, ftp, ftps, sftp)
    var parsedUrl;
    try {
      parsedUrl = new URL(effectiveUrl);
    } catch (e) {
      console.debug('[Fluxa AutoCapture] Skipped: invalid URL', effectiveUrl);
      return false;
    }

    var allowedSchemes = ['http:', 'https:', 'ftp:', 'ftps:', 'sftp:'];
    if (allowedSchemes.indexOf(parsedUrl.protocol) === -1) {
      console.debug('[Fluxa AutoCapture] Skipped: disallowed protocol', parsedUrl.protocol);
      return false;
    }

    // 4. Excluded domains check (both target URL hostname and initiating page referrer hostname)
    var excludedDomains = options && options.excludedDomains ? options.excludedDomains : [];
    if (isDomainExcluded(parsedUrl.hostname, excludedDomains)) {
      console.debug('[Fluxa AutoCapture] Skipped: excluded domain', parsedUrl.hostname);
      return false;
    }
    if (downloadItem.referrer) {
      try {
        var refHost = new URL(downloadItem.referrer).hostname;
        if (isDomainExcluded(refHost, excludedDomains)) {
          console.debug('[Fluxa AutoCapture] Skipped: excluded referrer domain', refHost);
          return false;
        }
      } catch (e) {}
    }

    // 5. Min size check
    // ONLY apply minSizeBytes when a positive size is actually known (fileSize > 0 && fileSize < minSizeBytes).
    // NEVER reject a download just because fileSize <= 0 (e.g. -1 or 0 in Firefox before Content-Length is resolved).
    var minSizeBytes = options && options.minSizeBytes !== undefined ? options.minSizeBytes : DEFAULT_MIN_SIZE_BYTES;
    var fileSize = typeof downloadItem.fileSize === 'number'
      ? downloadItem.fileSize
      : (typeof downloadItem.totalBytes === 'number' ? downloadItem.totalBytes : -1);

    if (fileSize > 0 && fileSize < minSizeBytes) {
      console.debug('[Fluxa AutoCapture] Skipped: known fileSize (%d) < minSizeBytes (%d)', fileSize, minSizeBytes);
      return false;
    }

    // 6. Check extension on BOTH downloadItem.filename (basename) AND downloadItem.url pathname
    var capturedExtensions = options && options.capturedExtensions ? options.capturedExtensions : DEFAULT_EXTENSIONS;
    var extList = capturedExtensions.map(function (e) { return e.toLowerCase(); });

    var filenameBase = (downloadItem.filename || '').split(/[\\/]/).pop() || '';
    if (filenameBase.toLowerCase().endsWith('.part')) {
      filenameBase = filenameBase.slice(0, -5);
    }
    var cleanFilename = filenameBase.toLowerCase();
    var cleanPathname = (parsedUrl.pathname || '').toLowerCase();

    var hasMatchingExt = extList.some(function (ext) {
      return cleanFilename.endsWith(ext) || cleanPathname.endsWith(ext);
    });

    if (hasMatchingExt) {
      console.debug('[Fluxa AutoCapture] Captured: matched extension', downloadItem.url);
      return true;
    }

    // 7. Check MIME type matching (binary / downloadable types even when URL has no file extension)
    var mime = downloadItem.mime || downloadItem.mimeType;
    if (isDownloadableMimeType(mime)) {
      console.debug('[Fluxa AutoCapture] Captured: matched downloadable MIME type', mime, downloadItem.url);
      return true;
    }

    // 8. If Min Size is explicitly set to 0, capture all downloads regardless of extension/MIME;
    //    otherwise capture if file size is explicitly known and >= minSizeBytes.
    if (minSizeBytes === 0 || (fileSize >= minSizeBytes && minSizeBytes > 0)) {
      console.debug('[Fluxa AutoCapture] Captured: size threshold satisfied', fileSize, minSizeBytes, downloadItem.url);
      return true;
    }

    console.debug('[Fluxa AutoCapture] Skipped: no matching extension or MIME type', downloadItem.url, mime);
    return false;
  }

  /**
   * Orchestrates full auto-capture flow for an onCreated download item:
   * checks shouldCapture, pauses browser download immediately before IPC/cold-start,
   * fetches cookies, sends to host, cancels+erases on ok: true, or resumes cleanly on failure.
   */
  async function handleDownloadCreated(downloadItem, deps) {
    var getSettings = deps.getSettings;
    var getCookies = deps.getCookies;
    var sendNativeMessage = deps.sendNativeMessage;
    var pauseDownload = deps.pauseDownload;
    var resumeDownload = deps.resumeDownload;
    var cancelDownload = deps.cancelDownload;
    var eraseDownload = deps.eraseDownload;
    var isAltHeld = deps.isAltHeld;

    var settings = await getSettings();
    var captureOpts = {
      enabled: settings.autoCaptureEnabled,
      minSizeBytes: settings.minSizeBytes,
      capturedExtensions: settings.capturedExtensions,
      excludedDomains: settings.excludedDomains,
      altKeyHeld: isAltHeld ? isAltHeld() : false,
    };

    if (!shouldCaptureDownload(downloadItem, captureOpts)) {
      return { captured: false, reason: 'filtered' };
    }

    // Pause immediately before async cookie/IPC handoff so fast downloads don't finish
    // writing a duplicate file while Fluxa cold-starts (skipped when caller holds
    // Chromium's onDeterminingFilename suggest() callback, which already holds disk writes).
    var pausedByFluxa = false;
    if (!deps.skipPause && pauseDownload) {
      try {
        await pauseDownload(downloadItem.id);
        pausedByFluxa = true;
      } catch (e) {}
    }

    var effectiveUrl = getEffectiveDownloadUrl(downloadItem);
    var cookieHeader = getCookies
      ? await getCookies(
          effectiveUrl,
          downloadItem.cookieStoreId,
          downloadItem.referrer || undefined
        )
      : '';

    var fileName = sanitizeDownloadFilename(downloadItem.filename);

    var fileSize = typeof downloadItem.fileSize === 'number' && downloadItem.fileSize > 0
      ? downloadItem.fileSize
      : (typeof downloadItem.totalBytes === 'number' && downloadItem.totalBytes > 0 ? downloadItem.totalBytes : undefined);

    var showDialog = settings.showDialogOnCapture !== false;
    var payload = {
      type: 'add_download',
      url: effectiveUrl,
      filename: fileName || undefined,
      referrer: downloadItem.referrer || undefined,
      cookies: cookieHeader || undefined,
      user_agent: typeof navigator !== 'undefined' ? navigator.userAgent : 'Mozilla/5.0 Fluxa/1.0',
      size: fileSize,
      content_type: downloadItem.mime || downloadItem.mimeType || undefined,
      show_dialog: showDialog,
      auto_start: !showDialog,
    };

    var res = await sendNativeMessage(payload);

    if (res && res.ok) {
      try {
        if (cancelDownload) await cancelDownload(downloadItem.id);
        if (eraseDownload) await eraseDownload({ id: downloadItem.id });
      } catch (err) {
        // Ignored if download already cancelled/removed
      }
      return { captured: true, ok: true, downloadId: res.download_id };
    } else {
      if (pausedByFluxa && resumeDownload) {
        try {
          await resumeDownload(downloadItem.id);
        } catch (err) {}
      }
      console.warn('[Fluxa] Native host rejected or unreachable; falling back to browser download', res);
      return { captured: true, ok: false, fallback: true, error: res && res.error };
    }
  }

  /**
   * Checks whether the Alt-key bypass is currently active, with automatic expiration.
   * Active if Alt is held down and last keydown occurred within 3000 ms,
   * or an explicit Alt-click was registered within `clickWindowMs` (default 2000 ms).
   */
  function isAltBypassActive(altState) {
    if (!altState) return false;
    var isAltPressed = Boolean(altState.isAltKeyPressed);
    var lastDown = typeof altState.lastAltKeyDownTimestamp === 'number' ? altState.lastAltKeyDownTimestamp : 0;
    var lastClick = typeof altState.lastAltClickTimestamp === 'number' ? altState.lastAltClickTimestamp : 0;
    var now = typeof altState.now === 'number' ? altState.now : Date.now();
    var clickWindowMs = typeof altState.clickWindowMs === 'number' ? altState.clickWindowMs : 2000;

    var isAltActive = isAltPressed && lastDown > 0 && (now - lastDown < 3000);
    var isAltClickRecent = lastClick > 0 && (now - lastClick < clickWindowMs);

    return isAltActive || isAltClickRecent;
  }

  var api = {
    DEFAULT_EXTENSIONS: DEFAULT_EXTENSIONS,
    DEFAULT_MIME_TYPES: DEFAULT_MIME_TYPES,
    DEFAULT_MIN_SIZE_BYTES: DEFAULT_MIN_SIZE_BYTES,
    isDownloadableMimeType: isDownloadableMimeType,
    isDomainExcluded: isDomainExcluded,
    sanitizeDownloadFilename: sanitizeDownloadFilename,
    serializeCookies: serializeCookies,
    shouldCaptureDownload: shouldCaptureDownload,
    handleDownloadCreated: handleDownloadCreated,
    isAltBypassActive: isAltBypassActive,
  };

  root.FluxaAutoCapture = api;

  if (typeof module !== 'undefined' && module.exports) {
    module.exports = api;
    module.exports.default = api;
    Object.assign(module.exports, api);
  }
})(typeof globalThis !== 'undefined' ? globalThis : this);
