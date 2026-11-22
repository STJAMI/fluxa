/**
 * Fluxa WebExtension Popup Controller
 */

const api = typeof browser !== 'undefined' ? browser : chrome;

document.addEventListener('DOMContentLoaded', async () => {
  const statusBadge = document.getElementById('status-badge');
  const statusText = document.getElementById('status-text');
  const mediaList = document.getElementById('media-list');
  const mediaCount = document.getElementById('media-count');
  const toggleAutoCapture = document.getElementById('toggle-auto-capture');
  const toggleShowDialog = document.getElementById('toggle-show-dialog');
  const toggleVideoButton = document.getElementById('toggle-video-button');
  const toggleExcludeSite = document.getElementById('toggle-exclude-site');
  const excludeSiteLabel = document.getElementById('exclude-site-label');
  const inputMinSize = document.getElementById('input-min-size');
  const openDesktopApp = document.getElementById('open-desktop-app');

  let currentTab = null;
  let currentHostname = '';

  // 1. Get Active Tab
  try {
    const tabs = await api.tabs.query({ active: true, currentWindow: true });
    if (tabs && tabs[0]) {
      currentTab = tabs[0];
      if (currentTab.url) {
        try {
          currentHostname = new URL(currentTab.url).hostname;
          if (currentHostname) {
            excludeSiteLabel.textContent = `Exclude ${currentHostname}`;
          }
        } catch {}
      }
    }
  } catch (err) {
    console.warn('Could not query active tab:', err);
  }

  // 2. Fetch Native Host Connection Status
  try {
    api.runtime.sendMessage({ type: 'GET_STATUS' }, (res) => {
      if (res && res.connected) {
        statusBadge.className = 'status-badge connected';
        statusText.textContent = 'Connected';
      } else {
        statusBadge.className = 'status-badge disconnected';
        statusText.textContent = 'Fluxa not running';
      }
    });
  } catch (err) {
    statusBadge.className = 'status-badge disconnected';
    statusText.textContent = 'Fluxa not running';
  }

  // 3. Load Settings from Storage
  try {
    const stored = await api.storage.local.get(null);
    toggleAutoCapture.checked = stored.autoCaptureEnabled !== false;
    if (toggleShowDialog) {
      toggleShowDialog.checked = stored.showDialogOnCapture !== false;
    }
    toggleVideoButton.checked = stored.videoButtonEnabled !== false;

    const minBytes = stored.minSizeBytes !== undefined ? stored.minSizeBytes : 1024 * 1024;
    inputMinSize.value = Math.round(minBytes / (1024 * 1024));

    const excluded = stored.excludedDomains || [];
    if (currentHostname && excluded.includes(currentHostname)) {
      toggleExcludeSite.checked = true;
    }
  } catch (err) {
    console.warn('Failed to load settings:', err);
  }

  // 4. Load Detected Tab Media
  if (currentTab && currentTab.id) {
    api.runtime.sendMessage({ type: 'GET_TAB_MEDIA', tabId: currentTab.id }, (res) => {
      if (res && Array.isArray(res.items) && res.items.length > 0) {
        mediaCount.textContent = res.items.length;
        mediaList.innerHTML = '';

        for (const item of res.items) {
          const row = document.createElement('div');
          row.className = 'media-item';

          const info = document.createElement('div');
          info.className = 'media-info';

          const title = document.createElement('span');
          title.className = 'media-title';
          title.textContent = item.title || item.url.split('/').pop()?.split('?')[0] || 'Media Stream';
          title.title = item.url;

          const meta = document.createElement('span');
          meta.className = 'media-meta';
          meta.textContent = `${item.mediaType.toUpperCase()} ${item.contentType ? `• ${item.contentType}` : ''}`;

          info.appendChild(title);
          info.appendChild(meta);

          const btn = document.createElement('button');
          btn.className = 'media-download-btn';
          btn.textContent = 'Download';
          btn.addEventListener('click', () => {
            btn.textContent = 'Sent!';
            api.runtime.sendMessage({
              type: 'CAPTURE_VIDEO_ELEMENT',
              url: item.url,
              title: item.title,
              pageUrl: currentTab.url,
            });
            setTimeout(() => {
              btn.textContent = 'Download';
            }, 2000);
          });

          row.appendChild(info);
          row.appendChild(btn);
          mediaList.appendChild(row);
        }
      } else {
        mediaCount.textContent = '0';
        mediaList.innerHTML = '<div class="empty-state">No media detected on this tab yet</div>';
      }
    });
  }

  // 5. Change Handlers
  toggleAutoCapture.addEventListener('change', async () => {
    await api.storage.local.set({ autoCaptureEnabled: toggleAutoCapture.checked });
  });

  if (toggleShowDialog) {
    toggleShowDialog.addEventListener('change', async () => {
      await api.storage.local.set({ showDialogOnCapture: toggleShowDialog.checked });
    });
  }

  toggleVideoButton.addEventListener('change', async () => {
    await api.storage.local.set({ videoButtonEnabled: toggleVideoButton.checked });
  });

  toggleExcludeSite.addEventListener('change', async () => {
    if (!currentHostname) return;
    const stored = await api.storage.local.get('excludedDomains');
    let excluded = stored.excludedDomains || [];

    if (toggleExcludeSite.checked) {
      if (!excluded.includes(currentHostname)) {
        excluded.push(currentHostname);
      }
    } else {
      excluded = excluded.filter((d) => d !== currentHostname);
    }
    await api.storage.local.set({ excludedDomains: excluded });
  });

  inputMinSize.addEventListener('change', async () => {
    const mb = Math.max(0, parseInt(inputMinSize.value, 10) || 0);
    inputMinSize.value = mb;
    await api.storage.local.set({ minSizeBytes: mb * 1024 * 1024 });
  });

  openDesktopApp.addEventListener('click', () => {
    window.location.href = 'fluxa://open';
  });
});
