/**
 * Fluxa WebExtension Popup Controller
 * Classic script (zero ES module import/export syntax) compatible with Firefox Promise APIs
 * and Chromium callback fallback.
 */
(function (root) {
  'use strict';

  function getExtApi() {
    if (typeof browser !== 'undefined' && browser) {
      return { raw: browser, isPromise: true };
    }
    if (typeof chrome !== 'undefined' && chrome) {
      return { raw: chrome, isPromise: false };
    }
    return { raw: null, isPromise: false };
  }

  function extSendMessage(msg) {
    var ctx = getExtApi();
    if (!ctx.raw || !ctx.raw.runtime || !ctx.raw.runtime.sendMessage) {
      return Promise.resolve({ ok: false, error: 'host_unreachable' });
    }
    if (ctx.isPromise) {
      try {
        return Promise.resolve(ctx.raw.runtime.sendMessage(msg)).catch(function () {
          return { ok: false, error: 'host_unreachable' };
        });
      } catch (e) {
        return Promise.resolve({ ok: false, error: 'host_unreachable' });
      }
    }
    return new Promise(function (resolve) {
      try {
        ctx.raw.runtime.sendMessage(msg, function (res) {
          if (ctx.raw.runtime && ctx.raw.runtime.lastError) {
            resolve({ ok: false, error: 'host_unreachable' });
          } else {
            resolve(res);
          }
        });
      } catch (e) {
        resolve({ ok: false, error: 'host_unreachable' });
      }
    });
  }

  function extStorageGet(keys) {
    var ctx = getExtApi();
    if (!ctx.raw || !ctx.raw.storage || !ctx.raw.storage.local) {
      return Promise.resolve({});
    }
    if (ctx.isPromise) {
      try {
        return Promise.resolve(ctx.raw.storage.local.get(keys))
          .then(function (v) { return v || {}; })
          .catch(function () { return {}; });
      } catch (e) {
        return Promise.resolve({});
      }
    }
    return new Promise(function (resolve) {
      try {
        ctx.raw.storage.local.get(keys, function (stored) {
          resolve(stored || {});
        });
      } catch (e) {
        resolve({});
      }
    });
  }

  function extStorageSet(items) {
    var ctx = getExtApi();
    if (!ctx.raw || !ctx.raw.storage || !ctx.raw.storage.local) {
      return Promise.resolve();
    }
    if (ctx.isPromise) {
      try {
        return Promise.resolve(ctx.raw.storage.local.set(items)).catch(function () {});
      } catch (e) {
        return Promise.resolve();
      }
    }
    return new Promise(function (resolve) {
      try {
        ctx.raw.storage.local.set(items, function () {
          resolve();
        });
      } catch (e) {
        resolve();
      }
    });
  }

  function extTabsQuery(queryInfo) {
    var ctx = getExtApi();
    if (!ctx.raw || !ctx.raw.tabs || !ctx.raw.tabs.query) {
      return Promise.resolve([]);
    }
    if (ctx.isPromise) {
      try {
        return Promise.resolve(ctx.raw.tabs.query(queryInfo))
          .then(function (tabs) { return tabs || []; })
          .catch(function () { return []; });
      } catch (e) {
        return Promise.resolve([]);
      }
    }
    return new Promise(function (resolve) {
      try {
        ctx.raw.tabs.query(queryInfo, function (tabs) {
          resolve(tabs || []);
        });
      } catch (e) {
        resolve([]);
      }
    });
  }

  function renderEmptyMediaState(container) {
    if (!container) return;
    var empty = document.createElement('div');
    empty.className = 'empty-state';
    empty.textContent = 'No media detected on this tab yet';
    container.replaceChildren(empty);
  }

  async function initPopup() {
    var statusBadge = document.getElementById('status-badge');
    var statusText = document.getElementById('status-text');
    var mediaList = document.getElementById('media-list');
    var mediaCount = document.getElementById('media-count');
    var toggleAutoCapture = document.getElementById('toggle-auto-capture');
    var toggleShowDialog = document.getElementById('toggle-show-dialog');
    var toggleVideoButton = document.getElementById('toggle-video-button');
    var toggleExcludeSite = document.getElementById('toggle-exclude-site');
    var excludeSiteLabel = document.getElementById('exclude-site-label');
    var inputMinSize = document.getElementById('input-min-size');
    var openDesktopApp = document.getElementById('open-desktop-app');

    var currentTab = null;
    var currentHostname = '';

    // 1. Get Active Tab
    try {
      var tabs = await extTabsQuery({ active: true, currentWindow: true });
      if (tabs && tabs[0]) {
        currentTab = tabs[0];
        if (currentTab.url) {
          try {
            currentHostname = new URL(currentTab.url).hostname;
            if (currentHostname && excludeSiteLabel) {
              excludeSiteLabel.textContent = 'Exclude ' + currentHostname;
            }
          } catch (e) {}
        }
      }
    } catch (err) {
      console.warn('Could not query active tab:', err);
    }

    // 2. Fetch Native Host Connection Status
    try {
      var statusRes = await extSendMessage({ type: 'GET_STATUS' });
      if (statusBadge && statusText) {
        if (statusRes && statusRes.connected) {
          statusBadge.className = 'status-badge connected';
          statusText.textContent = 'Connected';
        } else {
          statusBadge.className = 'status-badge disconnected';
          statusText.textContent = 'Fluxa not running';
        }
      }
    } catch (err) {
      if (statusBadge && statusText) {
        statusBadge.className = 'status-badge disconnected';
        statusText.textContent = 'Fluxa not running';
      }
    }

    // 3. Load Settings from Storage
    try {
      var stored = await extStorageGet(null);
      if (toggleAutoCapture) {
        toggleAutoCapture.checked = stored.autoCaptureEnabled !== false;
      }
      if (toggleShowDialog) {
        toggleShowDialog.checked = stored.showDialogOnCapture !== false;
      }
      if (toggleVideoButton) {
        toggleVideoButton.checked = stored.videoButtonEnabled !== false;
      }

      var minBytes = stored.minSizeBytes !== undefined ? stored.minSizeBytes : 1024 * 1024;
      if (inputMinSize) {
        inputMinSize.value = Math.round(minBytes / (1024 * 1024));
      }

      var excluded = stored.excludedDomains || [];
      if (toggleExcludeSite && currentHostname && excluded.includes(currentHostname)) {
        toggleExcludeSite.checked = true;
      }
    } catch (err) {
      console.warn('Failed to load settings:', err);
    }

    // 4. Load Detected Tab Media
    if (currentTab && currentTab.id && mediaList && mediaCount) {
      var mediaRes = await extSendMessage({ type: 'GET_TAB_MEDIA', tabId: currentTab.id });
      if (mediaRes && Array.isArray(mediaRes.items) && mediaRes.items.length > 0) {
        mediaCount.textContent = String(mediaRes.items.length);
        var fragment = document.createDocumentFragment();

        mediaRes.items.forEach(function (item) {
          var row = document.createElement('div');
          row.className = 'media-item';

          var info = document.createElement('div');
          info.className = 'media-info';

          var title = document.createElement('span');
          title.className = 'media-title';
          var fallbackName = (item.url || '').split('/').pop();
          if (fallbackName) {
            fallbackName = fallbackName.split('?')[0];
          }
          title.textContent = item.title || fallbackName || 'Media Stream';
          title.title = item.url || '';

          var meta = document.createElement('span');
          meta.className = 'media-meta';
          var mediaKindLabel = (item.mediaType || 'media').toUpperCase();
          meta.textContent = item.contentType
            ? mediaKindLabel + ' \u2022 ' + item.contentType
            : mediaKindLabel;

          info.appendChild(title);
          info.appendChild(meta);

          var btn = document.createElement('button');
          btn.className = 'media-download-btn';
          btn.textContent = 'Download';
          btn.addEventListener('click', function () {
            btn.textContent = 'Sent!';
            extSendMessage({
              type: 'CAPTURE_VIDEO_ELEMENT',
              url: item.url,
              title: item.title,
              pageUrl: currentTab.url,
            });
            setTimeout(function () {
              btn.textContent = 'Download';
            }, 2000);
          });

          row.appendChild(info);
          row.appendChild(btn);
          fragment.appendChild(row);
        });

        mediaList.replaceChildren(fragment);
      } else {
        mediaCount.textContent = '0';
        renderEmptyMediaState(mediaList);
      }
    }

    // 5. Change Handlers
    if (toggleAutoCapture) {
      toggleAutoCapture.addEventListener('change', async function () {
        await extStorageSet({ autoCaptureEnabled: toggleAutoCapture.checked });
      });
    }

    if (toggleShowDialog) {
      toggleShowDialog.addEventListener('change', async function () {
        await extStorageSet({ showDialogOnCapture: toggleShowDialog.checked });
      });
    }

    if (toggleVideoButton) {
      toggleVideoButton.addEventListener('change', async function () {
        await extStorageSet({ videoButtonEnabled: toggleVideoButton.checked });
      });
    }

    if (toggleExcludeSite) {
      toggleExcludeSite.addEventListener('change', async function () {
        if (!currentHostname) return;
        var cur = await extStorageGet('excludedDomains');
        var excludedList = cur.excludedDomains || [];

        if (toggleExcludeSite.checked) {
          if (!excludedList.includes(currentHostname)) {
            excludedList.push(currentHostname);
          }
        } else {
          excludedList = excludedList.filter(function (d) {
            return d !== currentHostname;
          });
        }
        await extStorageSet({ excludedDomains: excludedList });
      });
    }

    if (inputMinSize) {
      inputMinSize.addEventListener('change', async function () {
        var mb = Math.max(0, parseInt(inputMinSize.value, 10) || 0);
        inputMinSize.value = mb;
        await extStorageSet({ minSizeBytes: mb * 1024 * 1024 });
      });
    }

    if (openDesktopApp) {
      openDesktopApp.addEventListener('click', async function () {
        await extSendMessage({ type: 'OPEN_DESKTOP_APP' });
      });
    }
  }

  if (typeof document !== 'undefined' && document.addEventListener) {
    document.addEventListener('DOMContentLoaded', initPopup);
  }

  var popupApi = {
    initPopup: initPopup,
    extSendMessage: extSendMessage,
    extStorageGet: extStorageGet,
    extStorageSet: extStorageSet,
    extTabsQuery: extTabsQuery,
    renderEmptyMediaState: renderEmptyMediaState,
  };

  if (root) {
    root.FluxaPopup = popupApi;
  }
  if (typeof module !== 'undefined' && module.exports) {
    module.exports = popupApi;
  }
})(typeof globalThis !== 'undefined' ? globalThis : (typeof window !== 'undefined' ? window : this));
