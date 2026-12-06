/**
 * Fluxa Floating Video Download Button Content Script
 * Uses Shadow DOM to isolate styles from the host page.
 * Single fixed overlay container + throttled pointer hit-testing works reliably even over
 * opaque player control bars (YouTube, Vimeo, Twitch) and fullscreen video with zero listener leaks.
 */
function getVideoExtApi() {
  if (typeof browser !== 'undefined' && browser) {
    return { raw: browser, isPromise: true };
  }
  if (typeof chrome !== 'undefined' && chrome) {
    return { raw: chrome, isPromise: false };
  }
  return { raw: null, isPromise: false };
}

function queryExtensionStorage(keys) {
  const ctx = getVideoExtApi();
  if (!ctx.raw || !ctx.raw.storage || !ctx.raw.storage.local) {
    return Promise.resolve({});
  }
  if (ctx.isPromise) {
    try {
      return Promise.resolve(ctx.raw.storage.local.get(keys))
        .then((v) => v || {})
        .catch(() => ({}));
    } catch (e) {
      return Promise.resolve({});
    }
  }
  return new Promise((resolve) => {
    try {
      ctx.raw.storage.local.get(keys, (stored) => resolve(stored || {}));
    } catch (e) {
      resolve({});
    }
  });
}

function sendExtensionMessage(msg, cb) {
  const ctx = getVideoExtApi();
  if (!ctx.raw || !ctx.raw.runtime || !ctx.raw.runtime.sendMessage) {
    cb({ ok: false, error: 'host_unreachable' });
    return;
  }
  if (ctx.isPromise) {
    try {
      Promise.resolve(ctx.raw.runtime.sendMessage(msg))
        .then((res) => cb(res))
        .catch(() => cb({ ok: false, error: 'host_unreachable' }));
    } catch (e) {
      cb({ ok: false, error: 'host_unreachable' });
    }
    return;
  }
  try {
    ctx.raw.runtime.sendMessage(msg, (res) => {
      if (ctx.raw.runtime && ctx.raw.runtime.lastError) {
        cb({ ok: false, error: 'host_unreachable' });
      } else {
        cb(res);
      }
    });
  } catch (e) {
    cb({ ok: false, error: 'host_unreachable' });
  }
}

(() => {
  if (typeof document === 'undefined' || typeof window === 'undefined') return;
  const ctx = getVideoExtApi();
  const api = ctx.raw;

  const dismissedVideos = new WeakSet();
  let videoButtonEnabled = true;
  let overlayContainer = null;
  let pillHost = null;
  let pillBtn = null;
  let currentVideo = null;
  let hoveringPill = false;
  let hideTimer = null;
  let pointerRafPending = false;
  let lastPointerX = -1;
  let lastPointerY = -1;

  function renderDefaultDownloadButton(btn) {
    const svgNS = 'http://www.w3.org/2000/svg';
    const svg = document.createElementNS(svgNS, 'svg');
    svg.setAttribute('class', 'fluxa-icon');
    svg.setAttribute('viewBox', '0 0 24 24');
    const path = document.createElementNS(svgNS, 'path');
    path.setAttribute(
      'd',
      'M19.35 10.04C18.67 6.59 15.64 4 12 4 9.11 4 6.6 5.64 5.35 8.04 2.34 8.36 0 10.91 0 14c0 3.31 2.69 6 6 6h13c2.76 0 5-2.24 5-5 0-2.64-2.05-4.78-4.65-4.96zM17 13l-5 5-5-5h3V9h4v4h3z'
    );
    svg.appendChild(path);

    const span = document.createElement('span');
    span.textContent = 'Download';
    btn.replaceChildren(svg, span);
  }

  function renderButtonLabel(btn, text) {
    const span = document.createElement('span');
    span.textContent = text;
    btn.replaceChildren(span);
  }

  function hidePillImmediate() {
    if (hideTimer) {
      clearTimeout(hideTimer);
      hideTimer = null;
    }
    if (pillHost) {
      pillHost.style.opacity = '0';
      pillHost.style.display = 'none';
    }
    currentVideo = null;
  }

  function scheduleHidePill() {
    if (hideTimer) clearTimeout(hideTimer);
    hideTimer = setTimeout(() => {
      if (!hoveringPill && pillHost) {
        pillHost.style.opacity = '0';
        setTimeout(() => {
          if (!hoveringPill && pillHost && pillHost.style.opacity === '0') {
            pillHost.style.display = 'none';
            currentVideo = null;
          }
        }, 180);
      }
    }, 180);
  }

  function ensureOverlayMounted() {
    const mountParent = document.fullscreenElement || document.documentElement;
    if (!mountParent) return null;

    if (!overlayContainer) {
      overlayContainer = document.createElement('div');
      overlayContainer.id = 'fluxa-video-overlays-container';
      overlayContainer.style.position = 'fixed';
      overlayContainer.style.inset = '0';
      overlayContainer.style.pointerEvents = 'none';
      overlayContainer.style.zIndex = '2147483647';
    }
    if (overlayContainer.parentNode !== mountParent) {
      mountParent.appendChild(overlayContainer);
    }

    if (!pillHost) {
      pillHost = document.createElement('div');
      pillHost.className = 'fluxa-floating-host';
      pillHost.style.position = 'fixed';
      pillHost.style.pointerEvents = 'auto';
      pillHost.style.display = 'none';
      pillHost.style.opacity = '0';
      pillHost.style.transition = 'opacity 0.18s ease';

      const shadow = pillHost.attachShadow({ mode: 'closed' });
      const style = document.createElement('style');
      style.textContent = `
        :host {
          all: initial;
          display: block;
        }
        .fluxa-btn-wrap {
          display: inline-flex;
          align-items: center;
          gap: 6px;
          background: rgba(15, 23, 42, 0.92);
          backdrop-filter: blur(8px);
          -webkit-backdrop-filter: blur(8px);
          border: 1px solid rgba(124, 92, 255, 0.5);
          border-radius: 8px;
          padding: 5px 8px;
          box-shadow: 0 4px 14px rgba(0, 0, 0, 0.45);
          font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, Helvetica, Arial, sans-serif;
          font-size: 13px;
          font-weight: 500;
          color: #F8FAFC;
          user-select: none;
          line-height: 1.2;
        }
        .fluxa-download-btn {
          display: inline-flex;
          align-items: center;
          gap: 6px;
          background: linear-gradient(135deg, #5B3CE8, #0891B2);
          color: #FFFFFF;
          border: none;
          border-radius: 6px;
          padding: 5px 10px;
          font-family: inherit;
          font-size: 12px;
          font-weight: 600;
          cursor: pointer;
          transition: opacity 0.15s ease, transform 0.15s ease;
        }
        .fluxa-download-btn:hover:not(:disabled) {
          opacity: 0.94;
          transform: scale(1.02);
        }
        .fluxa-download-btn:focus-visible,
        .fluxa-dismiss-btn:focus-visible {
          outline: 2px solid #22D3EE;
          outline-offset: 2px;
        }
        .fluxa-download-btn:disabled {
          opacity: 0.72;
          cursor: default;
        }
        .fluxa-icon {
          width: 14px;
          height: 14px;
          fill: currentColor;
          flex-shrink: 0;
        }
        .fluxa-dismiss-btn {
          background: transparent;
          border: none;
          color: #CBD5E1;
          font-family: inherit;
          font-size: 16px;
          line-height: 1;
          cursor: pointer;
          padding: 2px 5px;
          border-radius: 4px;
        }
        .fluxa-dismiss-btn:hover {
          color: #FFFFFF;
          background: rgba(255, 255, 255, 0.14);
        }
      `;

      const wrap = document.createElement('div');
      wrap.className = 'fluxa-btn-wrap';

      pillBtn = document.createElement('button');
      pillBtn.type = 'button';
      pillBtn.className = 'fluxa-download-btn';
      renderDefaultDownloadButton(pillBtn);

      const dismissBtn = document.createElement('button');
      dismissBtn.type = 'button';
      dismissBtn.className = 'fluxa-dismiss-btn';
      dismissBtn.title = 'Dismiss for this video';
      dismissBtn.setAttribute('aria-label', 'Dismiss Fluxa video download button');
      dismissBtn.textContent = '\u00D7';

      wrap.appendChild(pillBtn);
      wrap.appendChild(dismissBtn);
      shadow.appendChild(style);
      shadow.appendChild(wrap);

      pillHost.addEventListener('pointerenter', () => {
        hoveringPill = true;
        if (hideTimer) {
          clearTimeout(hideTimer);
          hideTimer = null;
        }
      });

      pillHost.addEventListener('pointerleave', () => {
        hoveringPill = false;
        scheduleHidePill();
      });

      dismissBtn.addEventListener('click', (e) => {
        e.stopPropagation();
        if (currentVideo) {
          dismissedVideos.add(currentVideo);
        }
        hoveringPill = false;
        hidePillImmediate();
      });

      function resetPill(delayMs) {
        setTimeout(() => {
          if (!pillBtn) return;
          pillBtn.disabled = false;
          renderDefaultDownloadButton(pillBtn);
        }, delayMs);
      }

      pillBtn.addEventListener('click', (e) => {
        e.stopPropagation();
        if (!currentVideo) return;
        handleVideoButtonClick(currentVideo, {
          sendMessage: sendExtensionMessage,
          setButtonState: (state, detail) => {
            if (!pillBtn) return;
            if (state === 'sending') {
              pillBtn.disabled = true;
              renderButtonLabel(pillBtn, 'Sending...');
            } else if (state === 'sent') {
              renderButtonLabel(pillBtn, 'Sent to Fluxa \u2713');
              resetPill(2000);
            } else if (state === 'offline') {
              renderButtonLabel(pillBtn, 'Fluxa offline');
              resetPill(2500);
            } else {
              let label = 'Failed';
              if (detail === 'no_stream_detected') {
                label = 'Play video first';
              } else if (detail === 'blob_url_unsupported') {
                label = 'Stream unavailable';
              } else if (detail === 'invalid_frame' || detail === 'security_violation' || detail === 'protocol_error') {
                label = 'Capture failed';
              } else if (typeof detail === 'string') {
                label = detail;
              }
              renderButtonLabel(pillBtn, label);
              resetPill(2500);
            }
          },
          documentTitle: document.title,
          pageHref: window.location.href,
        });
      });

      overlayContainer.appendChild(pillHost);
    }

    return pillHost;
  }

  function positionPillForVideo(video) {
    if (!video || !document.contains(video) || dismissedVideos.has(video)) {
      hidePillImmediate();
      return false;
    }
    const rect = video.getBoundingClientRect();
    if (
      rect.width < 120 ||
      rect.height < 80 ||
      rect.bottom <= 0 ||
      rect.top >= window.innerHeight ||
      rect.right <= 0 ||
      rect.left >= window.innerWidth
    ) {
      hidePillImmediate();
      return false;
    }
    const host = ensureOverlayMounted();
    if (!host) return false;

    const pillWidth = 152;
    const clampedLeft = Math.max(8, Math.min(window.innerWidth - pillWidth - 8, rect.right - pillWidth - 10));
    const clampedTop = Math.max(8, Math.min(window.innerHeight - 44, rect.top + 10));

    host.style.left = `${Math.round(clampedLeft)}px`;
    host.style.top = `${Math.round(clampedTop)}px`;
    host.style.display = 'block';
    host.style.opacity = '1';
    return true;
  }

  function findHoveredVideo(clientX, clientY) {
    const videos = document.querySelectorAll('video');
    let best = null;
    let bestArea = 0;
    for (let i = 0; i < videos.length; i++) {
      const v = videos[i];
      if (dismissedVideos.has(v)) continue;
      const r = v.getBoundingClientRect();
      if (r.width < 120 || r.height < 80) continue;
      if (clientX >= r.left && clientX <= r.right && clientY >= r.top && clientY <= r.bottom) {
        const area = r.width * r.height;
        if (area > bestArea) {
          bestArea = area;
          best = v;
        }
      }
    }
    return best;
  }

  function evaluatePointerHit() {
    pointerRafPending = false;
    if (!videoButtonEnabled) {
      hidePillImmediate();
      return;
    }
    if (hoveringPill && currentVideo) {
      positionPillForVideo(currentVideo);
      return;
    }
    const hit = findHoveredVideo(lastPointerX, lastPointerY);
    if (hit) {
      if (hideTimer) {
        clearTimeout(hideTimer);
        hideTimer = null;
      }
      currentVideo = hit;
      positionPillForVideo(hit);
    } else if (currentVideo) {
      scheduleHidePill();
    }
  }

  function initVideoButtonPreference() {
    queryExtensionStorage('videoButtonEnabled').then((stored) => {
      if (stored && stored.videoButtonEnabled === false) {
        videoButtonEnabled = false;
        hidePillImmediate();
      }
    });

    if (api && api.storage && api.storage.onChanged && api.storage.onChanged.addListener) {
      api.storage.onChanged.addListener((changes, areaName) => {
        if (
          (areaName === 'local' || !areaName) &&
          changes &&
          Object.prototype.hasOwnProperty.call(changes, 'videoButtonEnabled')
        ) {
          videoButtonEnabled = changes.videoButtonEnabled.newValue !== false;
          if (!videoButtonEnabled) {
            hidePillImmediate();
          }
        }
      });
    }
  }

  initVideoButtonPreference();

  window.addEventListener(
    'pointermove',
    (e) => {
      if (!videoButtonEnabled) return;
      lastPointerX = e.clientX;
      lastPointerY = e.clientY;
      if (!pointerRafPending) {
        pointerRafPending = true;
        window.requestAnimationFrame(evaluatePointerHit);
      }
    },
    { passive: true }
  );

  // Single shared capture-phase scroll, resize, and fullscreen listeners (zero per-video leaks)
  const repositionActive = () => {
    if (currentVideo && pillHost && pillHost.style.display !== 'none') {
      positionPillForVideo(currentVideo);
    }
  };
  window.addEventListener('scroll', repositionActive, { passive: true, capture: true });
  window.addEventListener('resize', repositionActive, { passive: true });
  document.addEventListener('fullscreenchange', () => {
    if (overlayContainer) {
      ensureOverlayMounted();
      repositionActive();
    }
  });
})();

/**
 * Handles floating video button click, immediate sending state and response feedback.
 */
function handleVideoButtonClick(video, deps) {
  const { sendMessage, setButtonState, documentTitle, pageHref } = deps;
  const currentSrc = (video && (video.currentSrc || video.src) || '').trim();

  setButtonState('sending');

  sendMessage(
    {
      type: 'CAPTURE_VIDEO_ELEMENT',
      videoSrc: currentSrc,
      url: currentSrc,
      title: documentTitle || 'Video',
      pageUrl: pageHref || '',
    },
    (response) => {
      if (!response || !response.ok) {
        const err = response && response.error;
        if (err === 'fluxa_not_running' || err === 'host_unreachable' || !response) {
          setButtonState('offline');
        } else {
          setButtonState('error', err);
        }
      } else {
        setButtonState('sent');
      }
    }
  );
}

if (typeof window !== 'undefined') {
  window.FluxaVideoButton = {
    handleVideoButtonClick,
    queryExtensionStorage,
    sendExtensionMessage,
  };
}
if (typeof module !== 'undefined' && module.exports) {
  module.exports = {
    handleVideoButtonClick,
    queryExtensionStorage,
    sendExtensionMessage,
  };
}
