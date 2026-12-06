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

  // Per-tab Alt-key tracking state (tabId -> { isAltKeyPressed, lastAltKeyDownTimestamp, lastAltClickTimestamp })
  const altStateByTab = new Map();
  let lastActiveAltTabId = 0;

  function getOrCreateAltState(tabId) {
    const key = typeof tabId === 'number' && tabId > 0 ? tabId : 0;
    let st = altStateByTab.get(key);
    if (!st) {
      st = {
        isAltKeyPressed: false,
        lastAltKeyDownTimestamp: 0,
        lastAltClickTimestamp: 0,
      };
      altStateByTab.set(key, st);
    }
    return st;
  }

  function resetAllAltKeysPressed() {
    altStateByTab.forEach((st) => {
      st.isAltKeyPressed = false;
      st.lastAltKeyDownTimestamp = 0;
    });
  }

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

  function getTopLevelSite(rawUrl) {
    try {
      const parsed = new URL(rawUrl);
      const reg = getRegistrableDomain(parsed.hostname) || parsed.hostname;
      return `${parsed.protocol}//${reg}`;
    } catch (e) {
      return null;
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

  function callDownloadsApi(methodName, arg) {
    if (!api || !api.downloads || typeof api.downloads[methodName] !== 'function') {
      return Promise.resolve();
    }
    if (typeof browser !== 'undefined' && browser && browser.downloads) {
      return Promise.resolve(browser.downloads[methodName](arg)).catch(() => {});
    }
    return new Promise((resolve) => {
      try {
        api.downloads[methodName](arg, () => {
          if (api.runtime) void api.runtime.lastError;
          resolve();
        });
      } catch (e) {
        resolve();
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
        '.zip', '.rar', '.7z', '.tar', '.gz', '.iso', '.exe', '.msi', '.bin', '.torrent',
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

  async function queryCookiesRaw(query) {
    if (typeof browser !== 'undefined' && browser && browser.cookies && browser.cookies.getAll) {
      return await browser.cookies.getAll(query);
    }
    return await new Promise((resolve) => {
      api.cookies.getAll(query, (list) => resolve(list || []));
    });
  }

  /**
   * Helper to fetch and serialize cookies for a given URL.
   * For cross-site requests (different registrable domain from `contextPageUrl`),
   * queries Firefox's partitioned cookie jar (Total Cookie Protection `partitionKey`)
   * and restricts unpartitioned cookies to `SameSite=None` (`no_restriction`).
   */
  async function getCookiesForUrl(url, cookieStoreId, contextPageUrl) {
    if (!api || !api.cookies || !api.cookies.getAll) return '';
    try {
      const isCrossSite = Boolean(contextPageUrl && !isSameSiteOrParentDomain(url, contextPageUrl));
      const baseQuery = { url };
      if (cookieStoreId) {
        baseQuery.storeId = cookieStoreId;
      }

      let cookies = [];
      if (isCrossSite) {
        const topLevelSite = getTopLevelSite(contextPageUrl);
        if (topLevelSite) {
          try {
            const partitioned = await queryCookiesRaw(
              Object.assign({}, baseQuery, { partitionKey: { topLevelSite } })
            );
            if (Array.isArray(partitioned) && partitioned.length > 0) {
              cookies = partitioned;
            }
          } catch (e) {}
        }
        if (cookies.length === 0) {
          const unpartitioned = await queryCookiesRaw(baseQuery);
          cookies = (Array.isArray(unpartitioned) ? unpartitioned : []).filter(
            (c) => c && c.sameSite === 'no_restriction'
          );
        }
      } else {
        const raw = await queryCookiesRaw(baseQuery);
        cookies = Array.isArray(raw) ? raw : [];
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
          title: 'Download link with Fluxa',
          contexts: ['link'],
        },
        {
          id: 'fluxa-download-media',
          title: 'Download media with Fluxa',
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

  // Sniff media requests from completed response headers ONLY (no duplicate onBeforeRequest
  // and no per-hit fluxa-host.exe spawning).
  function handleSniffedRequest(url, contentType, tabId, initiatorUrl, contentLength) {
    if (!mediaRegistry || tabId <= 0) return;

    if (typeof FluxaMediaSniffer !== 'undefined' && FluxaMediaSniffer.isMediaRequest(url, contentType)) {
      const mediaType = FluxaMediaSniffer.classifyMediaType(url, contentType);
      const added = mediaRegistry.addMedia(tabId, {
        url: url,
        contentType: contentType,
        mediaType: mediaType,
        size: contentLength,
      });

      if (added) {
        console.debug(
          '[Fluxa Sniffer] Detected media stream:',
          url,
          'contentType:',
          contentType,
          'size:',
          contentLength,
          'for tab:',
          tabId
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
        const tabId = sender && sender.tab ? sender.tab.id : 0;
        const st = getOrCreateAltState(tabId);
        st.isAltKeyPressed = Boolean(message.altKey);
        st.lastAltKeyDownTimestamp = st.isAltKeyPressed ? Date.now() : 0;
        if (st.isAltKeyPressed && tabId > 0) {
          lastActiveAltTabId = tabId;
        }
        return false;
      }
      if (message.type === 'ALT_CLICK_REGISTERED') {
        const tabId = sender && sender.tab ? sender.tab.id : 0;
        const st = getOrCreateAltState(tabId);
        st.lastAltClickTimestamp = message.timestamp || Date.now();
        if (tabId > 0) {
          lastActiveAltTabId = tabId;
        }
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
            const tabId =
              message.tabId || (sender && sender.tab ? sender.tab.id : null);
            // Prefer top-level tab URL/title for embedded iframes so yt-dlp & filenames reflect the host page
            const tabUrl = sender && sender.tab && sender.tab.url ? sender.tab.url : '';
            const pageUrl = message.directStream
              ? (message.pageUrl || tabUrl || '')
              : (tabUrl || message.pageUrl || '');
            const cookieStoreId =
              message.cookieStoreId || (sender && sender.tab ? sender.tab.cookieStoreId : undefined);
            const tabMedia = mediaRegistry && tabId ? mediaRegistry.getTabMedia(tabId) : [];

            let target = null;
            if (message.directStream && message.url && !message.url.startsWith('blob:')) {
              // User explicitly picked a specific stream in the extension popup
              const mType =
                message.mediaType ||
                (typeof FluxaMediaSniffer !== 'undefined'
                  ? FluxaMediaSniffer.classifyMediaType(message.url, message.contentType)
                  : 'direct');
              target = {
                url: message.url,
                mediaType: mType,
                contentType: message.contentType || '',
                source: 'popup_direct',
              };
            } else {
              if (typeof FluxaMediaSniffer !== 'undefined' && FluxaMediaSniffer.resolveMediaTargetForVideo) {
                target = FluxaMediaSniffer.resolveMediaTargetForVideo(
                  { src: message.url || message.videoSrc, contentType: message.contentType },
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
              cookieStoreId,
              pageUrl || tabUrl || undefined
            );

            const effectiveTitle =
              message.title || (sender && sender.tab && sender.tab.title) || '';
            const inferredExt =
              typeof FluxaMediaSniffer !== 'undefined' && FluxaMediaSniffer.inferExtensionFromMedia
                ? FluxaMediaSniffer.inferExtensionFromMedia(
                    targetUrl,
                    (target && target.contentType) || message.contentType,
                    target && target.mediaType
                  )
                : '.mp4';

            let filename;
            if (effectiveTitle) {
              if (typeof FluxaMediaSniffer !== 'undefined' && FluxaMediaSniffer.sanitizeCapturedFilename) {
                filename = FluxaMediaSniffer.sanitizeCapturedFilename(effectiveTitle, inferredExt);
              } else {
                let clean = effectiveTitle
                  .replace(/[\x00-\x1f\x7f\r\n]+/g, ' ')
                  .replace(/[\\/:*?"<>|]/g, '_')
                  .replace(/\.{2,}/g, '_')
                  .trim();
                clean = clean.slice(0, 120 - inferredExt.length).replace(/[\s._]+$/, '');
                filename = clean ? `${clean}${inferredExt}` : undefined;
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
              media_type:
                target && target.mediaType && target.mediaType !== 'page_fallback' && target.mediaType !== 'direct'
                  ? target.mediaType
                  : undefined,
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

  // Seed existing open tabs on extension startup so the very first navigation clears stale media properly.
  if (api && api.tabs && api.tabs.query) {
    try {
      const seedTabs = (tabs) => {
        if (Array.isArray(tabs)) {
          tabs.forEach((t) => {
            if (t && t.id && t.url) {
              tabUrls.set(t.id, t.url);
            }
          });
        }
      };
      if (typeof browser !== 'undefined' && browser && browser.tabs && browser.tabs.query) {
        Promise.resolve(browser.tabs.query({})).then(seedTabs).catch(() => {});
      } else {
        api.tabs.query({}, seedTabs);
      }
    } catch (e) {}
  }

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
      altStateByTab.delete(tabId);
      if (mediaRegistry) {
        console.debug('[Fluxa Sniffer] Tab closed: clearing tab media for tab', tabId);
        mediaRegistry.clearTab(tabId);
      }
    });
  }

  if (api && api.tabs && api.tabs.onActivated) {
    api.tabs.onActivated.addListener((activeInfo) => {
      resetAllAltKeysPressed();
      if (activeInfo && activeInfo.tabId) {
        lastActiveAltTabId = activeInfo.tabId;
      }
    });
  }
  if (api && api.windows && api.windows.onFocusChanged) {
    api.windows.onFocusChanged.addListener(() => {
      resetAllAltKeysPressed();
    });
  }

  // Sniff media strictly from successful GET response headers (200..299, http/https only)
  if (api && api.webRequest && api.webRequest.onHeadersReceived) {
    api.webRequest.onHeadersReceived.addListener(
      (details) => {
        if (!details || details.tabId <= 0) return;
        if (details.method && details.method.toUpperCase() !== 'GET') return;
        if (
          typeof details.statusCode === 'number' &&
          (details.statusCode < 200 || details.statusCode >= 300)
        ) {
          return;
        }
        if (
          !details.url ||
          (!details.url.startsWith('http://') && !details.url.startsWith('https://'))
        ) {
          return;
        }
        let contentType = '';
        let contentLength;
        if (details.responseHeaders) {
          for (let i = 0; i < details.responseHeaders.length; i++) {
            const h = details.responseHeaders[i];
            if (!h || !h.name || !h.value) continue;
            const lowerName = h.name.toLowerCase();
            if (lowerName === 'content-type') {
              contentType = h.value;
            } else if (lowerName === 'content-length') {
              const parsedLen = parseInt(h.value, 10);
              if (!Number.isNaN(parsedLen) && parsedLen > 0) {
                contentLength = parsedLen;
              }
            }
          }
        }
        handleSniffedRequest(
          details.url,
          contentType,
          details.tabId,
          details.initiator || details.documentUrl || '',
          contentLength
        );
      },
      { urls: ['http://*/*', 'https://*/*'] },
      ['responseHeaders']
    );
  }

  if (api && api.downloads && api.downloads.onCreated) {
    api.downloads.onCreated.addListener(async (downloadItem) => {
      const autoCapGlobal =
        (typeof window !== 'undefined' && window.FluxaAutoCapture) ||
        (root && root.FluxaAutoCapture);

      const now = Date.now();
      const checkTabAlt = (st) => {
        if (!st) return false;
        const payload = {
          isAltKeyPressed: st.isAltKeyPressed,
          lastAltKeyDownTimestamp: st.lastAltKeyDownTimestamp,
          lastAltClickTimestamp: st.lastAltClickTimestamp,
          now,
          clickWindowMs: 5000,
        };
        const active =
          autoCapGlobal && autoCapGlobal.isAltBypassActive
            ? autoCapGlobal.isAltBypassActive(payload)
            : (st.isAltKeyPressed && now - st.lastAltKeyDownTimestamp < 3000) ||
              now - st.lastAltClickTimestamp < 5000;
        if (st.isAltKeyPressed && now - st.lastAltKeyDownTimestamp >= 3000) {
          st.isAltKeyPressed = false;
          st.lastAltKeyDownTimestamp = 0;
        }
        return active;
      };

      const isAltHeld = () => {
        const activeSt = altStateByTab.get(lastActiveAltTabId);
        if (checkTabAlt(activeSt)) return true;
        const fallbackSt = altStateByTab.get(0);
        return checkTabAlt(fallbackSt);
      };

      if (autoCapGlobal && autoCapGlobal.handleDownloadCreated) {
        await autoCapGlobal.handleDownloadCreated(downloadItem, {
          getSettings: getExtensionSettings,
          getCookies: getCookiesForUrl,
          sendNativeMessage: sendNativeHostMessage,
          pauseDownload: (id) => callDownloadsApi('pause', id),
          resumeDownload: (id) => callDownloadsApi('resume', id),
          cancelDownload: (id) => callDownloadsApi('cancel', id),
          eraseDownload: (q) => callDownloadsApi('erase', q),
          isAltHeld,
        });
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
      if (info.menuItemId === 'fluxa-download-link') {
        const targetUrl = info.linkUrl;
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
          auto_start: false,
        });
      } else if (info.menuItemId === 'fluxa-download-media') {
        let targetUrl = info.srcUrl || info.linkUrl || '';
        let mediaType;
        if (targetUrl.startsWith('blob:') && tab && tab.id) {
          const tabMedia = mediaRegistry ? mediaRegistry.getTabMedia(tab.id) : [];
          if (typeof FluxaMediaSniffer !== 'undefined' && FluxaMediaSniffer.resolveMediaTargetForVideo) {
            const resolved = FluxaMediaSniffer.resolveMediaTargetForVideo(
              { src: targetUrl },
              tabMedia,
              tab.url || ''
            );
            if (resolved && resolved.url && !resolved.url.startsWith('blob:')) {
              targetUrl = resolved.url;
              mediaType = resolved.mediaType !== 'direct' ? resolved.mediaType : undefined;
            } else {
              return;
            }
          } else {
            return;
          }
        }
        if (!targetUrl || targetUrl.startsWith('blob:')) return;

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
          auto_start: false,
          media_type: mediaType,
        });
      } else if (info.menuItemId === 'fluxa-download-page') {
        if (!tab || !tab.id) return;

        try {
          // Scrape links inside current text selection if non-collapsed, otherwise all page links
          const scrapeCode = `(() => {
            const sel = window.getSelection && window.getSelection();
            let anchors = [];
            if (sel && !sel.isCollapsed && sel.rangeCount > 0) {
              const seen = new Set();
              const allLinks = document.querySelectorAll('a[href]');
              for (let i = 0; i < sel.rangeCount; i++) {
                const range = sel.getRangeAt(i);
                for (let j = 0; j < allLinks.length; j++) {
                  const a = allLinks[j];
                  try {
                    if (range.intersectsNode(a) && !seen.has(a.href)) {
                      seen.add(a.href);
                      anchors.push(a.href);
                    }
                  } catch (e) {}
                }
              }
            }
            if (anchors.length === 0) {
              anchors = Array.from(document.querySelectorAll('a[href]')).map(a => a.href);
            }
            return anchors.filter(h => h && (h.startsWith('http://') || h.startsWith('https://')));
          })()`;

          const results = await api.tabs.executeScript(tab.id, { code: scrapeCode });
          const allUrls = results && results[0] ? Array.from(new Set(results[0])).slice(0, 500) : [];
          if (allUrls.length === 0) return;

          // Split same-site URLs (eligible for tab cookies) from cross-site URLs (no first-party cookies)
          const sameSiteUrls = [];
          const crossSiteUrls = [];
          for (let i = 0; i < allUrls.length; i++) {
            const u = allUrls[i];
            if (tab.url && isSameSiteOrParentDomain(u, tab.url)) {
              sameSiteUrls.push(u);
            } else {
              crossSiteUrls.push(u);
            }
          }

          if (sameSiteUrls.length > 0) {
            const cookieHeader = await getCookiesForUrl(tab.url, tab.cookieStoreId, tab.url);
            await sendNativeHostMessage({
              type: 'batch_add_downloads',
              urls: sameSiteUrls,
              referrer: tab.url,
              cookies: cookieHeader || undefined,
              page_url: tab.url,
            });
          }

          if (crossSiteUrls.length > 0) {
            await sendNativeHostMessage({
              type: 'batch_add_downloads',
              urls: crossSiteUrls,
              referrer: tab.url,
              cookies: undefined,
              page_url: tab.url,
            });
          }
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
