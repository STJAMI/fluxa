/**
 * Fluxa WebExtension Background Service
 * Coordinates with `fluxa-host.exe` via Native Messaging (`com.fluxa.host`).
 */

const NATIVE_HOST = 'com.fluxa.host';

// Media registry instance
const mediaRegistry =
  typeof FluxaMediaSniffer !== 'undefined'
    ? new FluxaMediaSniffer.TabMediaRegistry()
    : null;

// In-memory state for Alt-key tracking
let lastAltClickTimestamp = 0;
let isAltKeyPressed = false;
let lastAltKeyDownTimestamp = 0;

// Fallback compatibility for Firefox `browser` vs Chrome `chrome`
const api = typeof browser !== 'undefined' ? browser : chrome;

/**
 * Loads extension configuration from local storage.
 */
async function getExtensionSettings() {
  const defaults = {
    autoCaptureEnabled: true,
    minSizeBytes: 1024 * 1024, // 1 MB
    capturedExtensions: (window.FluxaAutoCapture && window.FluxaAutoCapture.DEFAULT_EXTENSIONS) || [
      '.zip', '.rar', '.7z', '.tar', '.gz', '.iso', '.exe', '.msi', '.bin',
      '.mp4', '.mkv', '.avi', '.mov', '.webm', '.flv', '.mp3', '.pdf'
    ],
    excludedDomains: [],
    videoButtonEnabled: true,
    showDialogOnCapture: true,
  };

  try {
    const stored = await api.storage.local.get(null);
    return { ...defaults, ...stored };
  } catch (err) {
    return defaults;
  }
}

/**
 * Sends a typed frame to fluxa-host over Native Messaging.
 */
async function sendNativeHostMessage(message) {
  try {
    return await api.runtime.sendNativeMessage(NATIVE_HOST, message);
  } catch (err) {
    console.warn('[Fluxa] Native host messaging error:', err);
    return { ok: false, error: 'host_unreachable', message: String(err) };
  }
}

/**
 * Handles incoming runtime messages from content scripts / popup.
 */
api.runtime.onMessage.addListener((message, sender, sendResponse) => {
  if (!sender || (api.runtime && api.runtime.id && sender.id && sender.id !== api.runtime.id)) {
    return false;
  }
  if (!message || typeof message !== 'object') {
    return false;
  }
  if (message.type === 'ALT_KEY_STATE') {
    isAltKeyPressed = Boolean(message.altKey);
    lastAltKeyDownTimestamp = isAltKeyPressed ? Date.now() : 0;
  } else if (message.type === 'ALT_CLICK_REGISTERED') {
    lastAltClickTimestamp = message.timestamp || Date.now();
  } else if (message.type === 'GET_STATUS') {
    sendNativeHostMessage({ type: 'ping' }).then(sendResponse);
    return true; // Keep message channel open for async response
  } else if (message.type === 'GET_TAB_MEDIA') {
    const tabId = message.tabId || (sender && sender.tab ? sender.tab.id : null);
    const items = mediaRegistry && tabId ? mediaRegistry.getTabMedia(tabId) : [];
    sendResponse({ ok: true, items });
    return false;
  } else if (message.type === 'CAPTURE_VIDEO_ELEMENT') {
    (async () => {
      try {
        const tabId = sender && sender.tab ? sender.tab.id : null;
        const pageUrl = message.pageUrl || (sender && sender.tab ? sender.tab.url : '') || '';
        const tabMedia = mediaRegistry && tabId ? mediaRegistry.getTabMedia(tabId) : [];

        let target = null;
        if (typeof FluxaMediaSniffer !== 'undefined' && FluxaMediaSniffer.resolveMediaTargetForVideo) {
          target = FluxaMediaSniffer.resolveMediaTargetForVideo(
            { src: message.url || message.videoSrc },
            tabMedia,
            pageUrl
          );
        }

        // Fallback check: if no stream was detected yet, but the page is on a yt-dlp supported site,
        // route directly as yt-dlp page so Fluxa can open its Video Quality Picker
        if ((!target || target.error === 'no_stream_detected') && pageUrl) {
          const isYtdlp = typeof FluxaMediaSniffer !== 'undefined' && FluxaMediaSniffer.isYtdlpSupportedPage
            ? FluxaMediaSniffer.isYtdlpSupportedPage(pageUrl)
            : false;
          if (isYtdlp) {
            target = {
              url: pageUrl,
              mediaType: 'ytdlp',
              source: 'ytdlp_page',
            };
          }
        }

        if (target && target.error === 'no_stream_detected') {
          sendResponse({
            ok: false,
            error: 'no_stream_detected',
            message: 'No video stream detected yet. Play the video to allow stream sniffing.',
          });
          return;
        }

        let targetUrl = target && target.url ? target.url : (message.url || message.videoSrc);
        // Strict guard: NEVER send blob: URLs to fluxa-host
        if (!targetUrl || targetUrl.startsWith('blob:')) {
          sendResponse({
            ok: false,
            error: 'no_stream_detected',
            message: 'No direct media stream available yet. Play the video first.',
          });
          return;
        }

        const cookieHeader = await getCookiesForUrl(
          targetUrl,
          sender && sender.tab ? sender.tab.cookieStoreId : undefined,
          pageUrl || (sender && sender.tab ? sender.tab.url : undefined)
        );

        let filename;
        if (message.title) {
          if (typeof FluxaMediaSniffer !== 'undefined' && FluxaMediaSniffer.sanitizeCapturedFilename) {
            filename = FluxaMediaSniffer.sanitizeCapturedFilename(message.title, '.mp4');
          } else {
            let clean = message.title.replace(/[\x00-\x1f\x7f\r\n]+/g, ' ').replace(/[\\/:*?"<>|]/g, '_').replace(/\.{2,}/g, '_').trim();
            clean = clean.slice(0, 116).replace(/[\s._]+$/, '');
            filename = clean ? `${clean}.mp4` : undefined;
          }
        }

        const res = await sendNativeHostMessage({
          type: 'add_download',
          url: targetUrl,
          filename,
          referrer: pageUrl || undefined,
          cookies: cookieHeader || undefined,
          user_agent: navigator.userAgent,
          show_dialog: true,
          auto_start: false,
          media_type: target && target.mediaType !== 'page_fallback' ? target.mediaType : undefined,
        });

        sendResponse(res);
      } catch (err) {
        console.error('[Fluxa] Error capturing video element:', err);
        sendResponse({ ok: false, error: 'internal_error', message: String(err) });
      }
    })();
    return true;
  }
});

const tabUrls = new Map();

// Clear stale tab media ONLY on top-frame URL change to a different page
api.tabs.onUpdated.addListener((tabId, changeInfo, tab) => {
  if (typeof FluxaMediaSniffer !== 'undefined' && FluxaMediaSniffer.handleTabUpdated) {
    FluxaMediaSniffer.handleTabUpdated(mediaRegistry, tabUrls, tabId, changeInfo);
  } else if (changeInfo.url && mediaRegistry) {
    mediaRegistry.clearTab(tabId);
  }
});

api.tabs.onRemoved.addListener((tabId) => {
  tabUrls.delete(tabId);
  if (mediaRegistry) {
    console.debug('[Fluxa Sniffer] Tab closed: clearing tab media for tab', tabId);
    mediaRegistry.clearTab(tabId);
  }
});

// Clear Alt-held state on tab switch or window focus loss so Alt+Tab never gets stuck
if (api.tabs && api.tabs.onActivated) {
  api.tabs.onActivated.addListener(() => {
    isAltKeyPressed = false;
    lastAltKeyDownTimestamp = 0;
  });
}
if (api.windows && api.windows.onFocusChanged) {
  api.windows.onFocusChanged.addListener(() => {
    isAltKeyPressed = false;
    lastAltKeyDownTimestamp = 0;
  });
}

// Sniff media requests from web traffic (onBeforeRequest + onHeadersReceived)
function handleSniffedRequest(url, contentType, tabId, initiatorUrl) {
  if (!mediaRegistry || tabId <= 0) return;

  if (typeof FluxaMediaSniffer !== 'undefined' && FluxaMediaSniffer.isMediaRequest(url, contentType)) {
    const mediaType = FluxaMediaSniffer.classifyMediaType(url, contentType);
    const added = mediaRegistry.addMedia(tabId, {
      url: url,
      contentType: contentType,
      mediaType: mediaType,
    });

    if (added) {
      console.debug('[Fluxa Sniffer] Detected media stream:', url, 'contentType:', contentType, 'for tab:', tabId);
      sendNativeHostMessage({
        type: 'sniffed_media',
        media_url: url,
        page_url: initiatorUrl || '',
        tab_id: tabId,
        media_type: mediaType,
        quality: undefined,
      });
    }
  }
}

if (api.webRequest && api.webRequest.onBeforeRequest) {
  api.webRequest.onBeforeRequest.addListener(
    (details) => {
      handleSniffedRequest(
        details.url,
        '',
        details.tabId,
        details.initiator || details.documentUrl || ''
      );
    },
    { urls: ['<all_urls>'] }
  );
}

if (api.webRequest && api.webRequest.onHeadersReceived) {
  api.webRequest.onHeadersReceived.addListener(
    (details) => {
      let contentType = '';
      if (details.responseHeaders) {
        const ctHeader = details.responseHeaders.find(
          (h) => h.name.toLowerCase() === 'content-type'
        );
        if (ctHeader && ctHeader.value) {
          contentType = ctHeader.value;
        }
      }
      handleSniffedRequest(
        details.url,
        contentType,
        details.tabId,
        details.initiator || details.documentUrl || ''
      );
    },
    { urls: ['<all_urls>'] },
    ['responseHeaders']
  );
}

/**
 * Checks whether two URLs share the same host or parent registrable domain.
 */
function isSameSiteOrParentDomain(targetUrl, contextUrl) {
  if (!targetUrl || !contextUrl) return true;
  try {
    const h1 = new URL(targetUrl).hostname.toLowerCase();
    const h2 = new URL(contextUrl).hostname.toLowerCase();
    if (h1 === h2) return true;
    if (h1.endsWith('.' + h2) || h2.endsWith('.' + h1)) return true;
    const p1 = h1.split('.');
    const p2 = h2.split('.');
    if (p1.length >= 2 && p2.length >= 2) {
      const root1 = p1.slice(-2).join('.');
      const root2 = p2.slice(-2).join('.');
      return root1 === root2;
    }
    return false;
  } catch (e) {
    return false;
  }
}

/**
 * Helper to fetch and serialize cookies for a given URL.
 * For cross-origin subresources/links (different site from `contextPageUrl`),
 * restricts to `SameSite=None` (`no_restriction`) cookies to prevent cross-origin
 * first-party HttpOnly cookie leakage.
 */
async function getCookiesForUrl(url, cookieStoreId, contextPageUrl) {
  try {
    const query = { url };
    if (cookieStoreId) {
      query.storeId = cookieStoreId;
    }
    let cookies = await api.cookies.getAll(query);
    if (contextPageUrl && !isSameSiteOrParentDomain(url, contextPageUrl)) {
      cookies = cookies.filter((c) => c && c.sameSite === 'no_restriction');
    }
    if (window.FluxaAutoCapture && window.FluxaAutoCapture.serializeCookies) {
      return window.FluxaAutoCapture.serializeCookies(cookies);
    }
    return cookies.map(c => `${c.name}=${c.value}`).join('; ');
  } catch (e) {
    return '';
  }
}

/**
 * Auto-capture handler for browser.downloads.onCreated.
 */
api.downloads.onCreated.addListener(async (downloadItem) => {
  const settings = await getExtensionSettings();

  const altState = {
    isAltKeyPressed,
    lastAltKeyDownTimestamp,
    lastAltClickTimestamp,
    now: Date.now(),
  };

  const altHeld = window.FluxaAutoCapture && window.FluxaAutoCapture.isAltBypassActive
    ? window.FluxaAutoCapture.isAltBypassActive(altState)
    : ((isAltKeyPressed && (Date.now() - lastAltKeyDownTimestamp < 3000)) || (Date.now() - lastAltClickTimestamp < 2000));

  // Automatically reset stale Alt state if > 3 seconds old
  if (isAltKeyPressed && (Date.now() - lastAltKeyDownTimestamp >= 3000)) {
    isAltKeyPressed = false;
    lastAltKeyDownTimestamp = 0;
  }

  const captureOpts = {
    enabled: settings.autoCaptureEnabled,
    minSizeBytes: settings.minSizeBytes,
    capturedExtensions: settings.capturedExtensions,
    excludedDomains: settings.excludedDomains,
    altKeyHeld: altHeld,
  };

  const shouldCapture = window.FluxaAutoCapture
    ? window.FluxaAutoCapture.shouldCaptureDownload(downloadItem, captureOpts)
    : false;

  if (!shouldCapture) {
    return;
  }

  console.debug('[Fluxa AutoCapture] Intercepting download:', downloadItem.id, downloadItem.url);

  // Fetch cookies for the download URL
  const cookieHeader = await getCookiesForUrl(downloadItem.url, downloadItem.cookieStoreId);

  // Extract filename safely, stripping path and any '.part' suffix if Firefox added it
  let fileName = downloadItem.filename ? downloadItem.filename.split(/[\\/]/).pop() : undefined;
  if (fileName && fileName.toLowerCase().endsWith('.part')) {
    fileName = fileName.slice(0, -5);
  }

  const fileSize = typeof downloadItem.fileSize === 'number' && downloadItem.fileSize > 0
    ? downloadItem.fileSize
    : (typeof downloadItem.totalBytes === 'number' && downloadItem.totalBytes > 0 ? downloadItem.totalBytes : undefined);

  const showDialog = settings.showDialogOnCapture !== false;
  const payload = {
    type: 'add_download',
    url: downloadItem.url,
    filename: fileName || undefined,
    referrer: downloadItem.referrer || undefined,
    cookies: cookieHeader || undefined,
    user_agent: navigator.userAgent,
    size: fileSize,
    content_type: downloadItem.mime || downloadItem.mimeType || undefined,
    show_dialog: showDialog,
    auto_start: !showDialog,
  };

  // Forward to fluxa-host
  const res = await sendNativeHostMessage(payload);

  // SAFE FALLBACK: Only cancel browser download if host explicitly returns ok: true
  if (res && res.ok) {
    console.debug('[Fluxa AutoCapture] Successfully handed off to Fluxa; cancelling browser download:', downloadItem.id);
    try {
      await api.downloads.cancel(downloadItem.id);
      await api.downloads.erase({ id: downloadItem.id });
    } catch (err) {
      // Ignored if download already finished or cancelled
    }
  } else {
    console.warn('[Fluxa AutoCapture] Native host was unreachable or rejected capture; falling back to native browser download.', res);
  }
});

/**
 * Setup Context Menus.
 */
api.runtime.onInstalled.addListener(() => {
  api.contextMenus.create({
    id: 'fluxa-download-link',
    title: 'Download with Fluxa',
    contexts: ['link'],
  });

  api.contextMenus.create({
    id: 'fluxa-download-media',
    title: 'Download with Fluxa',
    contexts: ['image', 'video', 'audio'],
  });

  api.contextMenus.create({
    id: 'fluxa-download-page',
    title: 'Download all links with Fluxa',
    contexts: ['page', 'selection'],
  });
});

/**
 * Handle Context Menu clicks.
 */
api.contextMenus.onClicked.addListener(async (info, tab) => {
  if (info.menuItemId === 'fluxa-download-link' || info.menuItemId === 'fluxa-download-media') {
    const targetUrl = info.linkUrl || info.srcUrl;
    if (!targetUrl) return;

    const cookieHeader = await getCookiesForUrl(
      targetUrl,
      tab ? tab.cookieStoreId : undefined,
      tab ? tab.url : undefined
    );

    await sendNativeHostMessage({
      type: 'add_download',
      url: targetUrl,
      referrer: tab ? tab.url : undefined,
      cookies: cookieHeader || undefined,
      user_agent: navigator.userAgent,
      show_dialog: true,
    });
  } else if (info.menuItemId === 'fluxa-download-page') {
    if (!tab || !tab.id) return;

    try {
      // Collect all links from the page
      const results = await api.tabs.executeScript(tab.id, {
        code: `Array.from(document.querySelectorAll('a[href]')).map(a => a.href).filter(h => h.startsWith('http://') || h.startsWith('https://'))`,
      });

      const urls = results && results[0] ? Array.from(new Set(results[0])) : [];
      if (urls.length === 0) return;

      const cookieHeader = await getCookiesForUrl(tab.url, tab.cookieStoreId);

      await sendNativeHostMessage({
        type: 'batch_add_downloads',
        urls: urls.slice(0, 500),
        referrer: tab.url,
        cookies: cookieHeader || undefined,
        page_url: tab.url,
      });
    } catch (err) {
      console.warn('[Fluxa] Error gathering page links for batch download:', err);
    }
  }
});
