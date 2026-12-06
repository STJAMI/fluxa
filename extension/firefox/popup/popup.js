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

  function isHostMatchedByExcluded(hostname, excludedList) {
    if (!hostname || !Array.isArray(excludedList)) return false;
    var cleanHost = hostname.trim().toLowerCase().replace(/\.+$/, '');
    for (var i = 0; i < excludedList.length; i++) {
      var d = String(excludedList[i] || '').trim().toLowerCase().replace(/^\*\./, '').replace(/\.+$/, '');
      if (!d) continue;
      if (cleanHost === d || cleanHost.endsWith('.' + d)) {
        return true;
      }
    }
    return false;
  }

  function formatSizeShort(bytes) {
    if (typeof bytes !== 'number' || bytes <= 0 || !isFinite(bytes)) return '';
    if (bytes >= 1024 * 1024 * 1024) return (bytes / (1024 * 1024 * 1024)).toFixed(1) + ' GB';
    if (bytes >= 1024 * 1024) return (bytes / (1024 * 1024)).toFixed(1) + ' MB';
    if (bytes >= 1024) return Math.round(bytes / 1024) + ' KB';
    return bytes + ' B';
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
    var excludeSiteRow = document.getElementById('exclude-site-row');
    var excludeSiteLabel = document.getElementById('exclude-site-label');
    var inputMinSize = document.getElementById('input-min-size');
    var openDesktopApp = document.getElementById('open-desktop-app');
    var versionLabel = document.getElementById('version-label');

    // Read extension version dynamically from manifest.json
    try {
      var extCtx = getExtApi();
      if (versionLabel && extCtx.raw && extCtx.raw.runtime && extCtx.raw.runtime.getManifest) {
        var manifest = extCtx.raw.runtime.getManifest();
        if (manifest && manifest.version) {
          versionLabel.textContent = 'Fluxa v' + manifest.version;
        }
      }
    } catch (e) {}

    var currentTab = null;
    var currentHostname = '';
    var isWebTab = false;

    // 1. Get Active Tab first so media query can run in parallel with status + settings
    try {
      var tabs = await extTabsQuery({ active: true, currentWindow: true });
      if (tabs && tabs[0]) {
        currentTab = tabs[0];
        if (currentTab.url) {
          try {
            var parsedTab = new URL(currentTab.url);
            if (parsedTab.protocol === 'http:' || parsedTab.protocol === 'https:') {
              currentHostname = parsedTab.hostname;
              isWebTab = Boolean(currentHostname);
            }
          } catch (e) {}
        }
      }
    } catch (err) {
      console.warn('Could not query active tab:', err);
    }

    if (isWebTab && excludeSiteLabel) {
      excludeSiteLabel.textContent = 'Exclude ' + currentHostname;
    } else if (toggleExcludeSite) {
      toggleExcludeSite.disabled = true;
      if (excludeSiteRow) excludeSiteRow.classList.add('disabled');
      if (excludeSiteLabel) excludeSiteLabel.textContent = 'Exclude site (not a web page)';
    }

    // 2. Fetch Status, Storage Settings, and Active Tab Media in parallel
    var parallelResults = await Promise.all([
      extSendMessage({ type: 'GET_STATUS' }),
      extStorageGet(null),
      currentTab && currentTab.id
        ? extSendMessage({ type: 'GET_TAB_MEDIA', tabId: currentTab.id })
        : Promise.resolve({ ok: true, items: [] }),
    ]);

    var statusRes = parallelResults[0];
    var stored = parallelResults[1] || {};
    var mediaRes = parallelResults[2];

    // Update connection badge with distinct Bridge vs Desktop App states
    if (statusBadge && statusText) {
      if (statusRes && statusRes.connected) {
        statusBadge.className = 'status-badge connected';
        statusText.textContent = 'Connected';
      } else if (statusRes && statusRes.error === 'host_unreachable') {
        statusBadge.className = 'status-badge error';
        statusText.textContent = 'Bridge not installed';
      } else {
        statusBadge.className = 'status-badge disconnected';
        statusText.textContent = 'Fluxa not running';
      }
    }

    // Apply loaded preferences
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
      inputMinSize.value = String(Math.max(0, Math.min(10000, Math.round(minBytes / (1024 * 1024)))));
    }

    var excluded = Array.isArray(stored.excludedDomains) ? stored.excludedDomains : [];
    if (toggleExcludeSite && isWebTab && isHostMatchedByExcluded(currentHostname, excluded)) {
      toggleExcludeSite.checked = true;
    }

    // Render detected media list cleanly via safe DOM node construction
    if (mediaList && mediaCount) {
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
          var parts = [(item.mediaType || 'media').toUpperCase()];
          if (item.contentType) {
            parts.push(item.contentType.split(';')[0].trim());
          }
          var sizeStr = formatSizeShort(item.size);
          if (sizeStr) {
            parts.push(sizeStr);
          }
          meta.textContent = parts.join(' \u2022 ');

          info.appendChild(title);
          info.appendChild(meta);

          var btn = document.createElement('button');
          btn.type = 'button';
          btn.className = 'media-download-btn';
          btn.textContent = 'Download';
          btn.addEventListener('click', async function () {
            btn.disabled = true;
            btn.textContent = 'Sending...';
            var resp = await extSendMessage({
              type: 'CAPTURE_VIDEO_ELEMENT',
              url: item.url,
              title: item.title,
              contentType: item.contentType,
              mediaType: item.mediaType,
              directStream: true,
              tabId: currentTab ? currentTab.id : undefined,
              pageUrl: currentTab ? currentTab.url : undefined,
              cookieStoreId: currentTab ? currentTab.cookieStoreId : undefined,
            });
            if (resp && resp.ok) {
              btn.textContent = 'Sent \u2713';
            } else if (resp && (resp.error === 'host_unreachable' || resp.error === 'fluxa_not_running')) {
              btn.textContent = 'Offline';
            } else {
              btn.textContent = 'Failed';
            }
            setTimeout(function () {
              btn.disabled = false;
              btn.textContent = 'Download';
            }, 2200);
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

    // 3. Preference Change Handlers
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
        if (!isWebTab || !currentHostname) return;
        var cur = await extStorageGet('excludedDomains');
        var excludedList = Array.isArray(cur.excludedDomains) ? cur.excludedDomains.slice() : [];

        if (toggleExcludeSite.checked) {
          if (!excludedList.includes(currentHostname)) {
            excludedList.push(currentHostname);
          }
        } else {
          var cleanHost = currentHostname.toLowerCase();
          excludedList = excludedList.filter(function (d) {
            var cleanD = String(d || '').trim().toLowerCase().replace(/^\*\./, '');
            return cleanHost !== cleanD && !cleanHost.endsWith('.' + cleanD);
          });
        }
        await extStorageSet({ excludedDomains: excludedList });
      });
    }

    if (inputMinSize) {
      var commitMinSize = async function (normalizeField) {
        var parsed = parseInt(inputMinSize.value, 10);
        if (Number.isNaN(parsed)) {
          if (!normalizeField) return;
          parsed = 0;
        }
        var clamped = Math.max(0, Math.min(10000, parsed));
        if (normalizeField || parsed !== clamped) {
          inputMinSize.value = String(clamped);
        }
        await extStorageSet({ minSizeBytes: clamped * 1024 * 1024 });
      };
      inputMinSize.addEventListener('input', function () {
        commitMinSize(false);
      });
      inputMinSize.addEventListener('change', function () {
        commitMinSize(true);
      });
    }

    if (openDesktopApp) {
      openDesktopApp.addEventListener('click', async function () {
        openDesktopApp.disabled = true;
        await extSendMessage({ type: 'OPEN_DESKTOP_APP' });
        setTimeout(function () {
          openDesktopApp.disabled = false;
        }, 800);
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
    isHostMatchedByExcluded: isHostMatchedByExcluded,
  };

  if (root) {
    root.FluxaPopup = popupApi;
  }
  if (typeof module !== 'undefined' && module.exports) {
    module.exports = popupApi;
  }
})(typeof globalThis !== 'undefined' ? globalThis : (typeof window !== 'undefined' ? window : this));
