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

export const DEFAULT_MIN_SIZE_BYTES = 1024 * 1024; // 1 MB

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
    return false;
  }

  // 1. Check if auto-capture is globally enabled
  if (options && options.enabled === false) {
    return false;
  }

  // 2. Alt-key bypass check
  if (options && options.altKeyHeld) {
    return false;
  }

  // 3. Scheme check (only http, https, ftp, sftp)
  let parsedUrl;
  try {
    parsedUrl = new URL(downloadItem.url);
  } catch {
    return false;
  }

  const allowedSchemes = ['http:', 'https:', 'ftp:', 'ftps:', 'sftp:'];
  if (!allowedSchemes.includes(parsedUrl.protocol)) {
    return false;
  }

  // 4. Excluded domains check
  const excludedDomains = options?.excludedDomains || [];
  if (isDomainExcluded(parsedUrl.hostname, excludedDomains)) {
    return false;
  }

  // 5. Min size check
  // Note: If fileSize is 0 or negative, Content-Length was not provided by server; allow extension matching
  const minSizeBytes = options?.minSizeBytes !== undefined ? options.minSizeBytes : DEFAULT_MIN_SIZE_BYTES;
  const fileSize = downloadItem.fileSize;
  if (typeof fileSize === 'number' && fileSize > 0 && fileSize < minSizeBytes) {
    return false;
  }

  // 6. Extension match check
  const capturedExtensions = options?.capturedExtensions || DEFAULT_EXTENSIONS;
  const nameToCheck = (downloadItem.filename || parsedUrl.pathname || '').toLowerCase();
  const hasMatchingExt = capturedExtensions.some(ext => nameToCheck.endsWith(ext.toLowerCase()));

  // If size >= minSizeBytes and no extension or unknown extension, or if extension matches
  if (hasMatchingExt) {
    return true;
  }

  // If file size is explicitly larger than minSizeBytes (and minSizeBytes > 0)
  if (typeof fileSize === 'number' && fileSize >= minSizeBytes && minSizeBytes > 0) {
    return true;
  }

  return false;
}

// Attach to global for non-module WebExtension scripts
if (typeof window !== 'undefined') {
  window.FluxaAutoCapture = {
    DEFAULT_EXTENSIONS,
    DEFAULT_MIN_SIZE_BYTES,
    isDomainExcluded,
    serializeCookies,
    shouldCaptureDownload,
  };
}
