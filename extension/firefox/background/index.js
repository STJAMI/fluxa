/**
 * Fluxa WebExtension Background Service
 * Coordinates with `fluxa-host.exe` via Native Messaging (`com.fluxa.host`).
 * Classic script with zero ES module import/export syntax.
 */
(function (root) {
  'use strict';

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
  const api =
    typeof browser !== 'undefined'
      ? browser
      : (typeof chrome !== 'undefined' ? chrome : null);

  /**
   * Explicit multi-label public suffix set (ccTLD second-level domains + shared multi-tenant
   * cloud/hosting suffixes) so distinct tenants are never treated as same-site for cookie sharing.
   */
  const MULTI_LABEL_PUBLIC_SUFFIXES = new Set([
    // Multi-label ccTLD suffixes
    'co.uk', 'org.uk', 'ac.uk', 'gov.uk', 'me.uk', 'ltd.uk', 'plc.uk', 'net.uk',
    'com.au', 'net.au', 'org.au', 'edu.au', 'gov.au', 'asn.au', 'id.au',
    'co.jp', 'ne.jp', 'or.jp', 'ac.jp', 'go.jp', 'ed.jp', 'gr.jp', 'lg.jp',
    'co.nz', 'org.nz', 'net.nz', 'ac.nz', 'govt.nz',
    'com.br', 'org.br', 'net.br', 'gov.br', 'edu.br',
    'com.cn', 'net.cn', 'org.cn', 'gov.cn', 'edu.cn', 'ac.cn',
    'co.in', 'net.in', 'org.in', 'gov.in', 'ac.in', 'res.in',
    'co.kr', 'ne.kr', 'or.kr', 're.kr', 'pe.kr', 'go.kr', 'ac.kr',
    'com.mx', 'org.mx', 'net.mx', 'edu.mx', 'gob.mx',
    'com.sg', 'org.sg', 'net.sg', 'edu.sg', 'gov.sg',
    'com.tw', 'org.tw', 'net.tw', 'edu.tw', 'gov.tw', 'idv.tw',
    'com.hk', 'org.hk', 'net.hk', 'edu.hk', 'gov.hk', 'idv.hk',
    'co.za', 'org.za', 'net.za', 'ac.za', 'gov.za', 'web.za',
    'com.tr', 'org.tr', 'net.tr', 'edu.tr', 'gov.tr', 'bel.tr',
    'com.bd', 'org.bd', 'net.bd', 'edu.bd', 'gov.bd', 'ac.bd',
    // Shared multi-tenant hosting & CDN public suffixes
    'github.io',
    'gitlab.io',
    'pages.dev',
    'workers.dev',
    'netlify.app',
    'vercel.app',
    'herokuapp.com',
    'appspot.com',
    'cloudfront.net',
    's3.amazonaws.com',
    'azurewebsites.net',
    'web.app',
    'firebaseapp.com',
    'blogspot.com',
    'wordpress.com',
  ]);

  function isIpOrLocalHost(host) {
    if (!host) return false;
    if (host === 'localhost' || host.indexOf(':') !== -1) return true;
    if (host.startsWith('[') && host.endsWith(']')) return true;
    return /^\d{1,3}(\.\d{1,3}){3}$/.test(host);
  }

  /**
   * Computes the registrable domain (eTLD+1) for `hostname`, returning `null` if `hostname`
   * itself is a bare TLD or public suffix.
   */
  function getRegistrableDomain(hostname) {
    if (!hostname || typeof hostname !== 'string') return null;
    const host = hostname.trim().toLowerCase().replace(/\.+$/, '');
    if (!host) return null;
    if (isIpOrLocalHost(host)) return host;

    if (MULTI_LABEL_PUBLIC_SUFFIXES.has(host)) {
      return null;
    }

    const labels = host.split('.');
    if (labels.length < 2) {
      return null;
    }

    if (labels.length >= 3) {
      const last3 = labels.slice(-3).join('.');
      if (MULTI_LABEL_PUBLIC_SUFFIXES.has(last3)) {
        return labels.length >= 4 ? labels.slice(-4).join('.') : null;
      }
    }

    const last2 = labels.slice(-2).join('.');
    if (MULTI_LABEL_PUBLIC_SUFFIXES.has(last2)) {
      return labels.length >= 3 ? labels.slice(-3).join('.') : null;
    }

    return last2;
  }

  /**
   * Checks whether two URLs share the same host or same registrable site (eTLD+1).
   */
  function isSameSiteOrParentDomain(targetUrl, contextUrl) {
    if (!targetUrl || !contextUrl) return true;
    try {
      const h1 = new URL(targetUrl).hostname.toLowerCase().replace(/\.+$/, '');
      const h2 = new URL(contextUrl).hostname.toLowerCase().replace(/\.+$/, '');
      if (!h1 || !h2) return false;
      if (h1 === h2) return true;
      const r1 = getRegistrableDomain(h1);
      const r2 = getRegistrableDomain(h2);
      return Boolean(r1 && r2 && r1 === r2);
    } catch (e) {
      return false;
    }
  }

  /**
   * Maps sniffed stream metadata into a valid Rust `DownloadKind` (`snake_case`) variant.
   */
  function mapSniffedMediaKind(url, mediaType) {
    if (mediaType === 'hls') return 'hls';
    if (mediaType === 'dash') return 'dash';
    if (mediaType === 'ytdlp' || mediaType === 'yt_dlp') return 'yt_dlp';
    try {
      const proto = new URL(url).protocol.toLowerCase();
      if (proto === 'http:') return 'http';
      if (proto === 'ftp:') return 'ftp';
      if (proto === 'ftps:') return 'ftps';
      if (proto === 'sftp:') return 'sftp';
    } catch (e) {}
    return 'https';
  }

  /**
   * Builds a Rust-compatible `SniffedMedia` native messaging frame (`SniffedMediaItem`).
   */
  function buildSniffedMediaPayload(rawUrl, contentType, tabId, initiatorUrl, mediaType, registryItem) {
    const effectiveUrl = (registryItem && registryItem.url) || rawUrl;
    return {
      type: 'sniffed_media',
      id:
        (registryItem && registryItem.id) ||
        'media_' + Date.now() + '_' + Math.random().toString(36).slice(2, 7),
      tab_id: tabId,
      tab_url: initiatorUrl || '',
      tab_title: (registryItem && registryItem.title) || 'Detected Media',
      media_url: effectiveUrl,
      content_type: contentType || '',
      size:
        registryItem && typeof registryItem.size === 'number' && registryItem.size > 0
          ? registryItem.size
          : null,
      kind: mapSniffedMediaKind(effectiveUrl, mediaType),
      detected_at: Math.floor(Date.now() / 1000),
      headers: {},
    };
  }

  function storageLocalGet(keys) {
    if (!api || !api.storage || !api.storage.local) return Promise.resolve({});
    if (typeof browser !== 'undefined' && browser) {
      return Promise.resolve(browser.storage.local.get(keys))
        .then((v) => v || {})
        .catch(() => ({}));
    }
    return new Promise((resolve) => {
      try {
        api.storage.local.get(keys, (stored) => resolve(stored || {}));
      } catch (e) {
        resolve({});
      }
    });
  }

  /**
   * Loads extension configuration from local storage.
   */
  async function getExtensionSettings() {
    const autoCapGlobal =
      (typeof window !== 'undefined' && window.FluxaAutoCapture) ||
      (root && root.FluxaAutoCapture);
    const defaults = {
      autoCaptureEnabled: true,
      minSizeBytes: 1024 * 1024, // 1 MB
      capturedExtensions: (autoCapGlobal && autoCapGlobal.DEFAULT_EXTENSIONS) || [
        '.zip', '.rar', '.7z', '.tar', '.gz', '.iso', '.exe', '.msi', '.bin',
        '.mp4', '.mkv', '.avi', '.mov', '.webm', '.flv', '.mp3', '.pdf',
      ],
      excludedDomains: [],
      videoButtonEnabled: true,
      showDialogOnCapture: true,
    };

    try {
      const stored = await storageLocalGet(null);
      return Object.assign({}, defaults, stored);
    } catch (err) {
      return defaults;
    }
  }

  /**
   * Sends a typed frame to fluxa-host over Native Messaging.
   */
  async function sendNativeHostMessage(message) {
    if (!api || !api.runtime || !api.runtime.sendNativeMessage) {
      return { ok: false, error: 'host_unreachable', message: 'Native messaging unavailable' };
    }
    try {
      if (typeof browser !== 'undefined' && browser && browser.runtime && browser.runtime.sendNativeMessage) {
        return await browser.runtime.sendNativeMessage(NATIVE_HOST, message);
      }
      return await new Promise((resolve) => {
        api.runtime.sendNativeMessage(NATIVE_HOST, message, (res) => {
          if (api.runtime && api.runtime.lastError) {
            resolve({
              ok: false,
              error: 'host_unreachable',
              message: String(api.runtime.lastError.message || api.runtime.lastError),
            });
          } else {
            resolve(res);
          }
        });
      });
    } catch (err) {
      console.warn('[Fluxa] Native host messaging error:', err);
      return { ok: false, error: 'host_unreachable', message: String(err) };
    }
  }

  /**
   * Helper to fetch and serialize cookies for a given URL.
   * For cross-site requests (different registrable domain from `contextPageUrl`),
   * restricts to `SameSite=None` (`no_restriction`) cookies to prevent cross-site
   * first-party HttpOnly cookie leakage.
   */
  async function getCookiesForUrl(url, cookieStoreId, contextPageUrl) {
    if (!api || !api.cookies || !api.cookies.getAll) return '';
    try {
      const query = { url };
      if (cookieStoreId) {
        query.storeId = cookieStoreId;
      }
      let cookies;
      if (typeof browser !== 'undefined' && browser && browser.cookies && browser.cookies.getAll) {
        cookies = await browser.cookies.getAll(query);
      } else {
        cookies = await new Promise((resolve) => {
          api.cookies.getAll(query, (list) => resolve(list || []));
        });
      }
      cookies = Array.isArray(cookies) ? cookies : [];
      if (contextPageUrl && !isSameSiteOrParentDomain(url, contextPageUrl)) {
        cookies = cookies.filter((c) => c && c.sameSite === 'no_restriction');
      }
      const autoCapGlobal =
        (typeof window !== 'undefined' && window.FluxaAutoCapture) ||
        (root && root.FluxaAutoCapture);
      if (autoCapGlobal && autoCapGlobal.serializeCookies) {
        return autoCapGlobal.serializeCookies(cookies);
      }
      return cookies.map((c) => `${c.name}=${c.value}`).join('; ');
    } catch (e) {
      return '';
    }
  }

  let contextMenuSetupChain = Promise.resolve();

  /**
   * Idempotently registers Fluxa context menu items at startup and on install/update.
   */
  function setupContextMenus() {
    if (!api || !api.contextMenus) return Promise.resolve();
    contextMenuSetupChain = contextMenuSetupChain.then(async () => {
      try {
        if (typeof browser !== 'undefined' && browser && browser.contextMenus && browser.contextMenus.removeAll) {
          await browser.contextMenus.removeAll();
        } else if (api.contextMenus.removeAll) {
          await new Promise((resolve) => {
            try {
              api.contextMenus.removeAll(() => resolve());
            } catch (e) {
              resolve();
            }
          });
        }
      } catch (e) {}

      const items = [
        {
          id: 'fluxa-download-link',
          title: 'Download with Fluxa',
          contexts: ['link'],
        },
        {
          id: 'fluxa-download-media',
          title: 'Download with Fluxa',
          contexts: ['image', 'video', 'audio'],
        },
        {
          id: 'fluxa-download-page',
          title: 'Download all links with Fluxa',
          contexts: ['page', 'selection'],
        },
      ];

      for (const item of items) {
        try {
          api.contextMenus.create(item, () => {
            if (api.runtime) {
              void api.runtime.lastError;
            }
          });
        } catch (e) {
          try {
            api.contextMenus.create(item);
          } catch (e2) {}
        }
      }
    });
    return contextMenuSetupChain;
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
        const tabItems = mediaRegistry.getTabMedia(tabId);
        const latest = tabItems.length > 0 ? tabItems[tabItems.length - 1] : null;
        console.debug('[Fluxa Sniffer] Detected media stream:', url, 'contentType:', contentType, 'for tab:', tabId);
        sendNativeHostMessage(
          buildSniffedMediaPayload(url, contentType, tabId, initiatorUrl, mediaType, latest)
        );
      }
    }
  }

  if (api && api.runtime && api.runtime.onMessage) {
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
        return false;
      }
      if (message.type === 'ALT_CLICK_REGISTERED') {
        lastAltClickTimestamp = message.timestamp || Date.now();
        return false;
      }
      if (message.type === 'GET_STATUS') {
        sendNativeHostMessage({ type: 'ping' }).then(sendResponse);
        return true;
      }
      if (message.type === 'OPEN_DESKTOP_APP') {
        sendNativeHostMessage({ type: 'open_app' }).then(sendResponse);
        return true;
      }
      if (message.type === 'GET_TAB_MEDIA') {
        const tabId = message.tabId || (sender && sender.tab ? sender.tab.id : null);
        const items = mediaRegistry && tabId ? mediaRegistry.getTabMedia(tabId) : [];
        sendResponse({ ok: true, items });
        return false;
      }
      if (message.type === 'CAPTURE_VIDEO_ELEMENT') {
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

            if ((!target || target.error === 'no_stream_detected') && pageUrl) {
              const isYtdlp =
                typeof FluxaMediaSniffer !== 'undefined' && FluxaMediaSniffer.isYtdlpSupportedPage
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

            const targetUrl = target && target.url ? target.url : (message.url || message.videoSrc);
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
                let clean = message.title
                  .replace(/[\x00-\x1f\x7f\r\n]+/g, ' ')
                  .replace(/[\\/:*?"<>|]/g, '_')
                  .replace(/\.{2,}/g, '_')
                  .trim();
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
              user_agent: typeof navigator !== 'undefined' ? navigator.userAgent : 'Mozilla/5.0 Fluxa/1.0',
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
      return false;
    });
  }

  const tabUrls = new Map();

  if (api && api.tabs && api.tabs.onUpdated) {
    api.tabs.onUpdated.addListener((tabId, changeInfo) => {
      if (typeof FluxaMediaSniffer !== 'undefined' && FluxaMediaSniffer.handleTabUpdated) {
        FluxaMediaSniffer.handleTabUpdated(mediaRegistry, tabUrls, tabId, changeInfo);
      } else if (changeInfo && changeInfo.url && mediaRegistry) {
        mediaRegistry.clearTab(tabId);
      }
    });
  }

  if (api && api.tabs && api.tabs.onRemoved) {
    api.tabs.onRemoved.addListener((tabId) => {
      tabUrls.delete(tabId);
      if (mediaRegistry) {
        console.debug('[Fluxa Sniffer] Tab closed: clearing tab media for tab', tabId);
        mediaRegistry.clearTab(tabId);
      }
    });
  }

  if (api && api.tabs && api.tabs.onActivated) {
    api.tabs.onActivated.addListener(() => {
      isAltKeyPressed = false;
      lastAltKeyDownTimestamp = 0;
    });
  }
  if (api && api.windows && api.windows.onFocusChanged) {
    api.windows.onFocusChanged.addListener(() => {
      isAltKeyPressed = false;
      lastAltKeyDownTimestamp = 0;
    });
  }

  if (api && api.webRequest && api.webRequest.onBeforeRequest) {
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

  if (api && api.webRequest && api.webRequest.onHeadersReceived) {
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

  if (api && api.downloads && api.downloads.onCreated) {
    api.downloads.onCreated.addListener(async (downloadItem) => {
      const settings = await getExtensionSettings();
      const autoCapGlobal =
        (typeof window !== 'undefined' && window.FluxaAutoCapture) ||
        (root && root.FluxaAutoCapture);

      const altState = {
        isAltKeyPressed,
        lastAltKeyDownTimestamp,
        lastAltClickTimestamp,
        now: Date.now(),
      };

      const altHeld =
        autoCapGlobal && autoCapGlobal.isAltBypassActive
          ? autoCapGlobal.isAltBypassActive(altState)
          : (isAltKeyPressed && Date.now() - lastAltKeyDownTimestamp < 3000) ||
            Date.now() - lastAltClickTimestamp < 2000;

      if (isAltKeyPressed && Date.now() - lastAltKeyDownTimestamp >= 3000) {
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

      const shouldCapture = autoCapGlobal
        ? autoCapGlobal.shouldCaptureDownload(downloadItem, captureOpts)
        : false;

      if (!shouldCapture) {
        return;
      }

      console.debug('[Fluxa AutoCapture] Intercepting download:', downloadItem.id, downloadItem.url);

      const cookieHeader = await getCookiesForUrl(
        downloadItem.url,
        downloadItem.cookieStoreId,
        downloadItem.referrer || undefined
      );

      let fileName = downloadItem.filename ? downloadItem.filename.split(/[\\/]/).pop() : undefined;
      if (fileName && fileName.toLowerCase().endsWith('.part')) {
        fileName = fileName.slice(0, -5);
      }

      const fileSize =
        typeof downloadItem.fileSize === 'number' && downloadItem.fileSize > 0
          ? downloadItem.fileSize
          : typeof downloadItem.totalBytes === 'number' && downloadItem.totalBytes > 0
            ? downloadItem.totalBytes
            : undefined;

      const showDialog = settings.showDialogOnCapture !== false;
      const payload = {
        type: 'add_download',
        url: downloadItem.url,
        filename: fileName || undefined,
        referrer: downloadItem.referrer || undefined,
        cookies: cookieHeader || undefined,
        user_agent: typeof navigator !== 'undefined' ? navigator.userAgent : 'Mozilla/5.0 Fluxa/1.0',
        size: fileSize,
        content_type: downloadItem.mime || downloadItem.mimeType || undefined,
        show_dialog: showDialog,
        auto_start: !showDialog,
      };

      const res = await sendNativeHostMessage(payload);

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
  }

  // Register context menus at top-level startup AND on runtime.onInstalled
  setupContextMenus();
  if (api && api.runtime && api.runtime.onInstalled) {
    api.runtime.onInstalled.addListener(() => {
      setupContextMenus();
    });
  }

  if (api && api.contextMenus && api.contextMenus.onClicked) {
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
          user_agent: typeof navigator !== 'undefined' ? navigator.userAgent : 'Mozilla/5.0 Fluxa/1.0',
          show_dialog: true,
        });
      } else if (info.menuItemId === 'fluxa-download-page') {
        if (!tab || !tab.id) return;

        try {
          const results = await api.tabs.executeScript(tab.id, {
            code: "Array.from(document.querySelectorAll('a[href]')).map(a => a.href).filter(h => h.startsWith('http://') || h.startsWith('https://'))",
          });

          const urls = results && results[0] ? Array.from(new Set(results[0])) : [];
          if (urls.length === 0) return;

          const cookieHeader = await getCookiesForUrl(tab.url, tab.cookieStoreId, tab.url);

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
  }

  const exported = {
    MULTI_LABEL_PUBLIC_SUFFIXES,
    getRegistrableDomain,
    isSameSiteOrParentDomain,
    mapSniffedMediaKind,
    buildSniffedMediaPayload,
    getCookiesForUrl,
    setupContextMenus,
  };

  if (root) {
    root.FluxaBackground = exported;
  }
  if (typeof module !== 'undefined' && module.exports) {
    module.exports = exported;
  }
})(typeof globalThis !== 'undefined' ? globalThis : (typeof window !== 'undefined' ? window : this));
