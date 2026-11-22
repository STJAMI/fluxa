/**
 * Fluxa WebExtension Auto-Capture Logic
 */

export const DEFAULT_EXTENSIONS = [
  '.zip', '.rar', '.7z', '.tar', '.gz', '.bz2', '.xz',
  '.iso', '.img', '.bin',
  '.exe', '.msi', '.dmg', '.pkg', '.deb', '.rpm', '.apk',
  '.mp4', '.mkv', '.avi', '.mov', '.webm', '.flv',
  '.mp3', '.flac', '.wav',
  '.pdf'
];

export const DEFAULT_MIME_TYPES = [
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

export const DEFAULT_MIN_SIZE_BYTES = 1024 * 1024; // 1 MB

/**
 * Checks whether a MIME type represents a downloadable/binary resource.
 */
export function isDownloadableMimeType(mime) {
  if (!mime || typeof mime !== 'string') return false;
  const clean = mime.trim().toLowerCase().split(';')[0];
  if (clean.startsWith('video/') || clean.startsWith('audio/')) {
    return true;
  }
  return DEFAULT_MIME_TYPES.includes(clean);
}

/**
 * Checks whether a hostname matches any excluded domain in the list.
 * Supports exact domain match and subdomain matching (e.g. sub.example.com matches example.com).
 */
export function isDomainExcluded(hostname, excludedDomains) {
  if (!hostname || !excludedDomains || !Array.isArray(excludedDomains)) {
    return false;
  }
  const cleanHost = hostname.trim().toLowerCase();
  for (const domain of excludedDomains) {
    const cleanDomain = domain.trim().toLowerCase();
    if (!cleanDomain) continue;
    if (cleanHost === cleanDomain || cleanHost.endsWith('.' + cleanDomain)) {
      return true;
    }
  }
  return false;
}

/**
 * Serializes an array of browser cookie objects into a standard `Cookie:` header string.
 */
export function serializeCookies(cookieList) {
  if (!cookieList || !Array.isArray(cookieList) || cookieList.length === 0) {
    return '';
  }
  return cookieList
    .filter(c => c && c.name && c.value !== undefined)
    .map(c => `${c.name}=${c.value}`)
    .join('; ');
}

/**
 * Evaluates whether an incoming browser download item should be intercepted and forwarded to Fluxa.
 */
export function shouldCaptureDownload(downloadItem, options) {
  if (!downloadItem || !downloadItem.url) {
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

  // 3. Scheme check (only http, https, ftp, sftp)
  let parsedUrl;
  try {
    parsedUrl = new URL(downloadItem.url);
  } catch {
    console.debug('[Fluxa AutoCapture] Skipped: invalid URL', downloadItem.url);
    return false;
  }

  const allowedSchemes = ['http:', 'https:', 'ftp:', 'ftps:', 'sftp:'];
  if (!allowedSchemes.includes(parsedUrl.protocol)) {
    console.debug('[Fluxa AutoCapture] Skipped: disallowed protocol', parsedUrl.protocol);
    return false;
  }

  // 4. Excluded domains check
  const excludedDomains = options?.excludedDomains || [];
  if (isDomainExcluded(parsedUrl.hostname, excludedDomains)) {
    console.debug('[Fluxa AutoCapture] Skipped: excluded domain', parsedUrl.hostname);
    return false;
  }

  // 5. Min size check
  // ONLY apply minSizeBytes when a positive size is actually known (fileSize > 0 && fileSize < minSizeBytes).
  // NEVER reject a download just because fileSize <= 0 (e.g. -1 or 0 in Firefox before Content-Length is resolved).
  const minSizeBytes = options?.minSizeBytes !== undefined ? options.minSizeBytes : DEFAULT_MIN_SIZE_BYTES;
  const fileSize = typeof downloadItem.fileSize === 'number'
    ? downloadItem.fileSize
    : (typeof downloadItem.totalBytes === 'number' ? downloadItem.totalBytes : -1);

  if (fileSize > 0 && fileSize < minSizeBytes) {
    console.debug('[Fluxa AutoCapture] Skipped: known fileSize (%d) < minSizeBytes (%d)', fileSize, minSizeBytes);
    return false;
  }

  // 6. Check extension on BOTH downloadItem.filename (basename) AND downloadItem.url pathname
  const capturedExtensions = options?.capturedExtensions || DEFAULT_EXTENSIONS;
  const extList = capturedExtensions.map(e => e.toLowerCase());

  let filenameBase = (downloadItem.filename || '').split(/[\\/]/).pop() || '';
  if (filenameBase.toLowerCase().endsWith('.part')) {
    filenameBase = filenameBase.slice(0, -5);
  }
  const cleanFilename = filenameBase.toLowerCase();
  const cleanPathname = (parsedUrl.pathname || '').toLowerCase();

  const hasMatchingExt = extList.some(ext =>
    cleanFilename.endsWith(ext) || cleanPathname.endsWith(ext)
  );

  if (hasMatchingExt) {
    console.debug('[Fluxa AutoCapture] Captured: matched extension', downloadItem.url);
    return true;
  }

  // 7. Check MIME type matching (binary / downloadable types even when URL has no file extension)
  const mime = downloadItem.mime || downloadItem.mimeType;
  if (isDownloadableMimeType(mime)) {
    console.debug('[Fluxa AutoCapture] Captured: matched downloadable MIME type', mime, downloadItem.url);
    return true;
  }

  // 8. If file size is explicitly known and larger than minSizeBytes (and minSizeBytes > 0)
  if (fileSize >= minSizeBytes && minSizeBytes > 0) {
    console.debug('[Fluxa AutoCapture] Captured: fileSize >= minSizeBytes', fileSize, downloadItem.url);
    return true;
  }

  console.debug('[Fluxa AutoCapture] Skipped: no matching extension or MIME type', downloadItem.url, mime);
  return false;
}

/**
 * Orchestrates full auto-capture flow for an onCreated download item:
 * checks shouldCapture, fetches cookies, sends to host, and only cancels/erases on ok: true.
 */
export async function handleDownloadCreated(downloadItem, deps) {
  const {
    getSettings,
    getCookies,
    sendNativeMessage,
    cancelDownload,
    eraseDownload,
    isAltHeld,
  } = deps;

  const settings = await getSettings();
  const captureOpts = {
    enabled: settings.autoCaptureEnabled,
    minSizeBytes: settings.minSizeBytes,
    capturedExtensions: settings.capturedExtensions,
    excludedDomains: settings.excludedDomains,
    altKeyHeld: isAltHeld ? isAltHeld() : false,
  };

  if (!shouldCaptureDownload(downloadItem, captureOpts)) {
    return { captured: false, reason: 'filtered' };
  }

  const cookieHeader = getCookies
    ? await getCookies(downloadItem.url, downloadItem.cookieStoreId)
    : '';

  let fileName = downloadItem.filename ? downloadItem.filename.split(/[\\/]/).pop() : undefined;
  if (fileName && fileName.toLowerCase().endsWith('.part')) {
    fileName = fileName.slice(0, -5);
  }

  const fileSize = typeof downloadItem.fileSize === 'number' && downloadItem.fileSize > 0
    ? downloadItem.fileSize
    : (typeof downloadItem.totalBytes === 'number' && downloadItem.totalBytes > 0 ? downloadItem.totalBytes : undefined);

  const payload = {
    type: 'add_download',
    url: downloadItem.url,
    filename: fileName || undefined,
    referrer: downloadItem.referrer || undefined,
    cookies: cookieHeader || undefined,
    user_agent: typeof navigator !== 'undefined' ? navigator.userAgent : 'Mozilla/5.0 Fluxa/1.0',
    size: fileSize,
    content_type: downloadItem.mime || downloadItem.mimeType || undefined,
    auto_start: true,
  };

  const res = await sendNativeMessage(payload);

  if (res && res.ok) {
    try {
      if (cancelDownload) await cancelDownload(downloadItem.id);
      if (eraseDownload) await eraseDownload({ id: downloadItem.id });
    } catch (err) {
      // Ignored
    }
    return { captured: true, ok: true, downloadId: res.download_id };
  } else {
    console.warn('[Fluxa] Native host rejected or unreachable; falling back to browser download', res);
    return { captured: true, ok: false, fallback: true, error: res?.error };
  }
}

// Attach to global for non-module WebExtension scripts
if (typeof window !== 'undefined') {
  window.FluxaAutoCapture = {
    DEFAULT_EXTENSIONS,
    DEFAULT_MIME_TYPES,
    DEFAULT_MIN_SIZE_BYTES,
    isDownloadableMimeType,
    isDomainExcluded,
    serializeCookies,
    shouldCaptureDownload,
    handleDownloadCreated,
  };
}
