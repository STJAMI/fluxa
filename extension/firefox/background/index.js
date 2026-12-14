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

  // Fallback compatibility for Firefox `browser` vs Chromium `chrome`
  const api =
    typeof browser !== 'undefined'
      ? browser
      : (typeof chrome !== 'undefined' ? chrome : null);

  function isManifestV3() {
    try {
      return Boolean(
        api &&
          api.runtime &&
          typeof api.runtime.getManifest === 'function' &&
          api.runtime.getManifest().manifest_version === 3
      );
    } catch (e) {
      return false;
    }
  }

  function hasSessionStorage() {
    return Boolean(api && api.storage && api.storage.session && api.storage.session.get && api.storage.session.set);
  }

  const SESSION_KEY_MEDIA = 'fluxa_session_tab_media';
  const SESSION_KEY_URLS = 'fluxa_session_tab_urls';
  const SESSION_KEY_ALT = 'fluxa_session_alt_state';

  const tabUrls = new Map();
  let sessionHydrated = false;
  let sessionHydratePromise = null;

  function sessionStorageGet(keys) {
    if (!hasSessionStorage()) return Promise.resolve({});
    try {
      const maybePromise = api.storage.session.get(keys);
      if (maybePromise && typeof maybePromise.then === 'function') {
        return maybePromise.then((v) => v || {}).catch(() => ({}));
      }
    } catch (e) {}
    return new Promise((resolve) => {
      try {
        api.storage.session.get(keys, (stored) => {
          if (api.runtime) void api.runtime.lastError;
          resolve(stored || {});
        });
      } catch (e) {
        resolve({});
      }
    });
  }

  function sessionStorageSet(payload) {
    if (!hasSessionStorage()) return Promise.resolve();
    try {
      const maybePromise = api.storage.session.set(payload);
      if (maybePromise && typeof maybePromise.then === 'function') {
        return maybePromise.catch(() => {});
      }
    } catch (e) {}
    return new Promise((resolve) => {
      try {
        api.storage.session.set(payload, () => {
          if (api.runtime) void api.runtime.lastError;
          resolve();
        });
      } catch (e) {
        resolve();
      }
    });
  }

  function persistSessionState() {
    if (!hasSessionStorage()) return Promise.resolve();
    const mediaObj = {};
    if (mediaRegistry && mediaRegistry.tabs) {
      mediaRegistry.tabs.forEach((items, tid) => {
        if (Array.isArray(items) && items.length > 0) {
          mediaObj[String(tid)] = items.slice(-50);
        }
      });
    }
    const urlsObj = {};
    tabUrls.forEach((u, tid) => {
      if (u) urlsObj[String(tid)] = u;
    });
    const altObj = {
      lastActiveAltTabId,
      tabs: {},
    };
    altStateByTab.forEach((st, tid) => {
      if (st && (st.isAltKeyPressed || st.lastAltClickTimestamp > 0)) {
        altObj.tabs[String(tid)] = st;
      }
    });
    return sessionStorageSet({
      [SESSION_KEY_MEDIA]: mediaObj,
      [SESSION_KEY_URLS]: urlsObj,
      [SESSION_KEY_ALT]: altObj,
    });
  }

  function ensureSessionHydrated() {
    if (sessionHydrated || !hasSessionStorage()) {
      sessionHydrated = true;
      return Promise.resolve();
    }
    if (sessionHydratePromise) return sessionHydratePromise;
    sessionHydratePromise = sessionStorageGet([
      SESSION_KEY_MEDIA,
      SESSION_KEY_URLS,
      SESSION_KEY_ALT,
    ])
      .then((stored) => {
        if (stored && stored[SESSION_KEY_MEDIA] && mediaRegistry && mediaRegistry.tabs) {
          const mediaObj = stored[SESSION_KEY_MEDIA];
          Object.keys(mediaObj).forEach((k) => {
            const tid = parseInt(k, 10);
            if (!Number.isNaN(tid) && Array.isArray(mediaObj[k])) {
              const existing = mediaRegistry.tabs.get(tid) || [];
              if (existing.length === 0) {
                mediaRegistry.tabs.set(tid, mediaObj[k]);
              } else {
                // Merge any newly sniffed items with restored session items without duplicating
                const merged = mediaObj[k].slice();
                existing.forEach((it) => {
                  if (!merged.some((m) => m.url === it.url || (m.dedupeKey && m.dedupeKey === it.dedupeKey))) {
                    merged.push(it);
                  }
                });
                mediaRegistry.tabs.set(tid, merged.slice(-50));
              }
            }
          });
        }
        if (stored && stored[SESSION_KEY_URLS]) {
          const urlsObj = stored[SESSION_KEY_URLS];
          Object.keys(urlsObj).forEach((k) => {
            const tid = parseInt(k, 10);
            if (!Number.isNaN(tid) && !tabUrls.has(tid) && typeof urlsObj[k] === 'string') {
              tabUrls.set(tid, urlsObj[k]);
            }
          });
        }
        if (stored && stored[SESSION_KEY_ALT] && typeof stored[SESSION_KEY_ALT] === 'object') {
          const altObj = stored[SESSION_KEY_ALT];
          if (!lastActiveAltTabId && typeof altObj.lastActiveAltTabId === 'number') {
            lastActiveAltTabId = altObj.lastActiveAltTabId;
          }
          if (altObj.tabs && typeof altObj.tabs === 'object') {
            Object.keys(altObj.tabs).forEach((k) => {
              const tid = parseInt(k, 10);
              if (!Number.isNaN(tid) && !altStateByTab.has(tid) && altObj.tabs[k]) {
                altStateByTab.set(tid, altObj.tabs[k]);
              }
            });
          }
        }
        sessionHydrated = true;
      })
      .catch(() => {
        sessionHydrated = true;
      });
    return sessionHydratePromise;
  }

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
    return await new Promise((resolve, reject) => {
      try {
        api.cookies.getAll(query, (list) => {
          if (api.runtime && api.runtime.lastError) {
            reject(new Error(String(api.runtime.lastError.message || api.runtime.lastError)));
          } else {
            resolve(list || []);
          }
        });
      } catch (e) {
        reject(e);
      }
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
        persistSessionState();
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
        persistSessionState();
        return false;
      }
      if (message.type === 'ALT_CLICK_REGISTERED') {
        const tabId = sender && sender.tab ? sender.tab.id : 0;
        const st = getOrCreateAltState(tabId);
        st.lastAltClickTimestamp = message.timestamp || Date.now();
        if (tabId > 0) {
          lastActiveAltTabId = tabId;
        }
        persistSessionState();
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
        if (!sessionHydrated && hasSessionStorage()) {
          ensureSessionHydrated().then(() => {
            const items = mediaRegistry && tabId ? mediaRegistry.getTabMedia(tabId) : [];
            sendResponse({ ok: true, items });
          });
          return true;
        }
        const items = mediaRegistry && tabId ? mediaRegistry.getTabMedia(tabId) : [];
        sendResponse({ ok: true, items });
        return false;
      }
      if (message.type === 'CAPTURE_VIDEO_ELEMENT') {
        (async () => {
          try {
            await ensureSessionHydrated();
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

  // Seed existing open tabs on extension startup so the very first navigation clears stale media properly.
  ensureSessionHydrated();
  if (api && api.tabs && api.tabs.query) {
    try {
      const seedTabs = (tabs) => {
        if (Array.isArray(tabs)) {
          tabs.forEach((t) => {
            if (t && t.id && t.url) {
              tabUrls.set(t.id, t.url);
            }
          });
          persistSessionState();
        }
      };
      if (typeof browser !== 'undefined' && browser && browser.tabs && browser.tabs.query) {
        Promise.resolve(browser.tabs.query({})).then(seedTabs).catch(() => {});
      } else {
        api.tabs.query({}, (tabs) => {
          if (api.runtime) void api.runtime.lastError;
          seedTabs(tabs);
        });
      }
    } catch (e) {}
  }

  if (api && api.tabs && api.tabs.onUpdated) {
    api.tabs.onUpdated.addListener((tabId, changeInfo) => {
      let mutated = false;
      if (typeof FluxaMediaSniffer !== 'undefined' && FluxaMediaSniffer.handleTabUpdated) {
        const cleared = FluxaMediaSniffer.handleTabUpdated(mediaRegistry, tabUrls, tabId, changeInfo);
        mutated = Boolean(cleared || (changeInfo && changeInfo.url));
      } else if (changeInfo && changeInfo.url && mediaRegistry) {
        mediaRegistry.clearTab(tabId);
        mutated = true;
      }
      if (mutated) {
        persistSessionState();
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
      persistSessionState();
    });
  }

  if (api && api.tabs && api.tabs.onActivated) {
    api.tabs.onActivated.addListener((activeInfo) => {
      resetAllAltKeysPressed();
      if (activeInfo && activeInfo.tabId) {
        lastActiveAltTabId = activeInfo.tabId;
      }
      persistSessionState();
    });
  }
  if (api && api.windows && api.windows.onFocusChanged) {
    api.windows.onFocusChanged.addListener(() => {
      resetAllAltKeysPressed();
      persistSessionState();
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

  function evaluateIsAltHeld(autoCapGlobal) {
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

    const activeSt = altStateByTab.get(lastActiveAltTabId);
    if (checkTabAlt(activeSt)) return true;
    const fallbackSt = altStateByTab.get(0);
    return checkTabAlt(fallbackSt);
  }

  const processedDownloadIds = new Set();
  function markDownloadProcessed(id) {
    if (typeof id !== 'number') return false;
    if (processedDownloadIds.has(id)) return false;
    processedDownloadIds.add(id);
    if (processedDownloadIds.size > 200) {
      const oldest = processedDownloadIds.values().next().value;
      if (oldest !== undefined) processedDownloadIds.delete(oldest);
    }
    return true;
  }

  const hasDeterminingFilename = Boolean(
    api && api.downloads && api.downloads.onDeterminingFilename && api.downloads.onDeterminingFilename.addListener
  );

  // Chromium (Chrome, Edge, Brave, Opera, Vivaldi): intercept in onDeterminingFilename where
  // Content-Disposition filename & finalUrl are already resolved and disk writes are held
  // until suggest() is called (eliminating duplicate partial files).
  if (hasDeterminingFilename) {
    api.downloads.onDeterminingFilename.addListener((downloadItem, suggest) => {
      let suggested = false;
      const callSuggestOnce = () => {
        if (suggested) return;
        suggested = true;
        try {
          if (typeof suggest === 'function') suggest();
        } catch (e) {}
      };

      if (!downloadItem || !markDownloadProcessed(downloadItem.id)) {
        callSuggestOnce();
        return false;
      }

      const safetyTimer = setTimeout(callSuggestOnce, 6000);
      (async () => {
        try {
          await ensureSessionHydrated();
          const autoCapGlobal =
            (typeof window !== 'undefined' && window.FluxaAutoCapture) ||
            (root && root.FluxaAutoCapture);
          if (autoCapGlobal && autoCapGlobal.handleDownloadCreated) {
            await autoCapGlobal.handleDownloadCreated(downloadItem, {
              getSettings: getExtensionSettings,
              getCookies: getCookiesForUrl,
              sendNativeMessage: sendNativeHostMessage,
              skipPause: true,
              cancelDownload: (id) => callDownloadsApi('cancel', id),
              eraseDownload: (q) => callDownloadsApi('erase', q),
              isAltHeld: () => evaluateIsAltHeld(autoCapGlobal),
            });
          }
        } catch (e) {
          console.warn('[Fluxa] onDeterminingFilename error:', e);
        } finally {
          clearTimeout(safetyTimer);
          callSuggestOnce();
        }
      })();
      return true;
    });
  }

  // Firefox / Gecko (no onDeterminingFilename): intercept directly in downloads.onCreated
  if (!hasDeterminingFilename && api && api.downloads && api.downloads.onCreated) {
    api.downloads.onCreated.addListener(async (downloadItem) => {
      if (!downloadItem || !markDownloadProcessed(downloadItem.id)) return;
      await ensureSessionHydrated();
      const autoCapGlobal =
        (typeof window !== 'undefined' && window.FluxaAutoCapture) ||
        (root && root.FluxaAutoCapture);

      if (autoCapGlobal && autoCapGlobal.handleDownloadCreated) {
        await autoCapGlobal.handleDownloadCreated(downloadItem, {
          getSettings: getExtensionSettings,
          getCookies: getCookiesForUrl,
          sendNativeMessage: sendNativeHostMessage,
          pauseDownload: (id) => callDownloadsApi('pause', id),
          resumeDownload: (id) => callDownloadsApi('resume', id),
          cancelDownload: (id) => callDownloadsApi('cancel', id),
          eraseDownload: (q) => callDownloadsApi('erase', q),
          isAltHeld: () => evaluateIsAltHeld(autoCapGlobal),
        });
      }
    });
  }

  // Register context menus on install/startup (and top-level on persistent MV2 background pages)
  if (!isManifestV3()) {
    setupContextMenus();
  }
  if (api && api.runtime && api.runtime.onInstalled) {
    api.runtime.onInstalled.addListener(() => {
      setupContextMenus();
    });
  }
  if (api && api.runtime && api.runtime.onStartup) {
    api.runtime.onStartup.addListener(() => {
      setupContextMenus();
    });
  }

  /**
   * Self-contained DOM link scraper executed via `chrome.scripting.executeScript` (MV3)
   * or `browser.tabs.executeScript` (MV2). Must never reference outer closures.
   */
  function scrapePageLinksInDom() {
    var sel = window.getSelection && window.getSelection();
    var anchors = [];
    if (sel && !sel.isCollapsed && sel.rangeCount > 0) {
      var seen = new Set();
      var allLinks = document.querySelectorAll('a[href]');
      for (var i = 0; i < sel.rangeCount; i++) {
        var range = sel.getRangeAt(i);
        for (var j = 0; j < allLinks.length; j++) {
          var a = allLinks[j];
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
      anchors = Array.from(document.querySelectorAll('a[href]')).map(function (a) {
        return a.href;
      });
    }
    return anchors.filter(function (h) {
      return h && (h.startsWith('http://') || h.startsWith('https://'));
    });
  }

  async function executeScrapeScript(tabId) {
    if (api && api.scripting && typeof api.scripting.executeScript === 'function') {
      try {
        const maybePromise = api.scripting.executeScript({
          target: { tabId: tabId },
          func: scrapePageLinksInDom,
        });
        if (maybePromise && typeof maybePromise.then === 'function') {
          const res = await maybePromise;
          return res && res[0] && Array.isArray(res[0].result) ? res[0].result : [];
        }
      } catch (e) {
        // Fallback to callback signature below if Promise call threw synchronously
      }
      return await new Promise((resolve) => {
        try {
          api.scripting.executeScript(
            { target: { tabId: tabId }, func: scrapePageLinksInDom },
            (res) => {
              if (api.runtime) void api.runtime.lastError;
              resolve(res && res[0] && Array.isArray(res[0].result) ? res[0].result : []);
            }
          );
        } catch (e) {
          resolve([]);
        }
      });
    }
    if (api && api.tabs && typeof api.tabs.executeScript === 'function') {
      const code = '(' + scrapePageLinksInDom.toString() + ')()';
      const results = await api.tabs.executeScript(tabId, { code: code });
      return results && Array.isArray(results[0]) ? results[0] : [];
    }
    return [];
  }

  if (api && api.contextMenus && api.contextMenus.onClicked) {
    api.contextMenus.onClicked.addListener(async (info, tab) => {
      await ensureSessionHydrated();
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
          const scraped = await executeScrapeScript(tab.id);
          const allUrls = Array.isArray(scraped) ? Array.from(new Set(scraped)).slice(0, 500) : [];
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
    scrapePageLinksInDom,
    executeScrapeScript,
    ensureSessionHydrated,
    persistSessionState,
  };

  if (root) {
    root.FluxaBackground = exported;
  }
  if (typeof module !== 'undefined' && module.exports) {
    module.exports = exported;
  }
})(typeof globalThis !== 'undefined' ? globalThis : (typeof window !== 'undefined' ? window : this));
