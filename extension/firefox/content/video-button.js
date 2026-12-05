/**
 * Fluxa Floating Video Download Button Content Script
 * Uses Shadow DOM to isolate styles from the host page.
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
    } catch {
      return Promise.resolve({});
    }
  }
  return new Promise((resolve) => {
    try {
      ctx.raw.storage.local.get(keys, (stored) => resolve(stored || {}));
    } catch {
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
    } catch {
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
  } catch {
    cb({ ok: false, error: 'host_unreachable' });
  }
}

(() => {
  if (typeof document === 'undefined') return;
  const ctx = getVideoExtApi();
  const api = ctx.raw;

  let attachedVideos = new WeakSet();
  let overlayContainer = null;
  let activeOverlays = new Map(); // video -> overlay element
  let videoButtonEnabled = true;

  function hideAllOverlays() {
    activeOverlays.forEach((host) => {
      host.style.display = 'none';
      host.style.opacity = '0';
    });
  }

  function initVideoButtonPreference() {
    queryExtensionStorage('videoButtonEnabled').then((stored) => {
      if (stored && stored.videoButtonEnabled === false) {
        videoButtonEnabled = false;
        hideAllOverlays();
      }
    });

    if (api && api.storage && api.storage.onChanged && api.storage.onChanged.addListener) {
      api.storage.onChanged.addListener((changes, areaName) => {
        if ((areaName === 'local' || !areaName) && changes && Object.prototype.hasOwnProperty.call(changes, 'videoButtonEnabled')) {
          videoButtonEnabled = changes.videoButtonEnabled.newValue !== false;
          if (!videoButtonEnabled) {
            hideAllOverlays();
          } else {
            scanForVideos();
          }
        }
      });
    }
  }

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

  initVideoButtonPreference();

  function getOrCreateOverlayContainer() {
    if (overlayContainer && document.contains(overlayContainer)) {
      return overlayContainer;
    }
    overlayContainer = document.createElement('div');
    overlayContainer.id = 'fluxa-video-overlays-container';
    overlayContainer.style.position = 'absolute';
    overlayContainer.style.top = '0';
    overlayContainer.style.left = '0';
    overlayContainer.style.width = '100%';
    overlayContainer.style.height = '100%';
    overlayContainer.style.pointerEvents = 'none';
    overlayContainer.style.zIndex = '2147483647';
    (document.body || document.documentElement).appendChild(overlayContainer);
    return overlayContainer;
  }

  function createFloatingButton(video) {
    if (attachedVideos.has(video)) return;
    attachedVideos.add(video);

    const host = document.createElement('div');
    host.className = 'fluxa-floating-host';
    host.style.position = 'absolute';
    host.style.pointerEvents = 'auto';
    host.style.display = 'none';
    host.style.transition = 'opacity 0.2s ease, transform 0.2s ease';

    const shadow = host.attachShadow({ mode: 'closed' });

    // Dark glass styling with #7C5CFF -> #22D3EE accent gradient
    const style = document.createElement('style');
    style.textContent = `
      .fluxa-btn-wrap {
        display: inline-flex;
        align-items: center;
        gap: 6px;
        background: rgba(15, 23, 42, 0.88);
        backdrop-filter: blur(8px);
        -webkit-backdrop-filter: blur(8px);
        border: 1px solid rgba(124, 92, 255, 0.45);
        border-radius: 8px;
        padding: 6px 10px;
        box-shadow: 0 4px 14px rgba(0, 0, 0, 0.4);
        font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, Helvetica, Arial, sans-serif;
        font-size: 13px;
        font-weight: 500;
        color: #F8FAFC;
        user-select: none;
      }
      .fluxa-download-btn {
        display: inline-flex;
        align-items: center;
        gap: 6px;
        background: linear-gradient(135deg, #7C5CFF, #22D3EE);
        color: #FFFFFF;
        border: none;
        border-radius: 6px;
        padding: 4px 10px;
        font-size: 12px;
        font-weight: 600;
        cursor: pointer;
        transition: opacity 0.15s ease, transform 0.15s ease;
      }
      .fluxa-download-btn:hover {
        opacity: 0.92;
        transform: scale(1.02);
      }
      .fluxa-download-btn:active {
        transform: scale(0.98);
      }
      .fluxa-icon {
        width: 14px;
        height: 14px;
        fill: currentColor;
      }
      .fluxa-dismiss-btn {
        background: transparent;
        border: none;
        color: #94A3B8;
        font-size: 16px;
        line-height: 1;
        cursor: pointer;
        padding: 2px 4px;
        border-radius: 4px;
      }
      .fluxa-dismiss-btn:hover {
        color: #F1F5F9;
        background: rgba(255, 255, 255, 0.1);
      }
    `;

    const wrap = document.createElement('div');
    wrap.className = 'fluxa-btn-wrap';

    const btn = document.createElement('button');
    btn.className = 'fluxa-download-btn';
    renderDefaultDownloadButton(btn);

    const dismissBtn = document.createElement('button');
    dismissBtn.className = 'fluxa-dismiss-btn';
    dismissBtn.title = 'Dismiss';
    dismissBtn.textContent = '\u00D7';

    wrap.appendChild(btn);
    wrap.appendChild(dismissBtn);
    shadow.appendChild(style);
    shadow.appendChild(wrap);

    const container = getOrCreateOverlayContainer();
    container.appendChild(host);
    activeOverlays.set(video, host);

    function updatePosition() {
      if (!video || !document.contains(video)) {
        host.remove();
        activeOverlays.delete(video);
        return;
      }
      const rect = video.getBoundingClientRect();
      if (rect.width < 120 || rect.height < 80 || rect.bottom < 0 || rect.top > window.innerHeight) {
        host.style.display = 'none';
        return;
      }
      const scrollX = window.scrollX || window.pageXOffset;
      const scrollY = window.scrollY || window.pageYOffset;
      host.style.left = `${rect.right + scrollX - 160}px`;
      host.style.top = `${rect.top + scrollY + 12}px`;
    }

    // Show on hover
    video.addEventListener('mouseenter', () => {
      if (!videoButtonEnabled) return;
      updatePosition();
      host.style.display = 'block';
      host.style.opacity = '1';
    });

    host.addEventListener('mouseenter', () => {
      if (!videoButtonEnabled) return;
      host.style.display = 'block';
      host.style.opacity = '1';
    });

    video.addEventListener('mouseleave', (e) => {
      if (!host.contains(e.relatedTarget)) {
        host.style.opacity = '0';
        setTimeout(() => {
          if (host.style.opacity === '0') host.style.display = 'none';
        }, 200);
      }
    });

    host.addEventListener('mouseleave', (e) => {
      if (!video.contains(e.relatedTarget)) {
        host.style.opacity = '0';
        setTimeout(() => {
          if (host.style.opacity === '0') host.style.display = 'none';
        }, 200);
      }
    });

    function resetPill(delayMs = 2000) {
      setTimeout(() => {
        btn.disabled = false;
        btn.style.opacity = '';
        renderDefaultDownloadButton(btn);
      }, delayMs);
    }

    // Dismiss button hides overlay
    dismissBtn.addEventListener('click', (e) => {
      e.stopPropagation();
      host.style.display = 'none';
    });

    // Download button click handler with immediate sending feedback and error handling
    btn.addEventListener('click', (e) => {
      e.stopPropagation();
      handleVideoButtonClick(video, {
        sendMessage: sendExtensionMessage,
        setButtonState: (state, detail) => {
          if (state === 'sending') {
            btn.disabled = true;
            btn.style.opacity = '0.75';
            renderButtonLabel(btn, 'Sending...');
          } else if (state === 'sent') {
            renderButtonLabel(btn, 'Sent to Fluxa \u2713');
            resetPill(2000);
          } else if (state === 'offline') {
            renderButtonLabel(btn, 'Fluxa offline');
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
            renderButtonLabel(btn, label);
            resetPill(2500);
          }
        },
        documentTitle: document.title,
        pageHref: window.location.href,
      });
    });

    window.addEventListener('scroll', updatePosition, { passive: true });
    window.addEventListener('resize', updatePosition, { passive: true });
  }

  function scanForVideos() {
    if (!videoButtonEnabled) return;
    const videos = document.querySelectorAll('video');
    videos.forEach(createFloatingButton);
  }

  // MutationObserver for dynamically added videos
  const observer = new MutationObserver(() => {
    scanForVideos();
  });

  if (document.body) {
    observer.observe(document.body, { childList: true, subtree: true });
    scanForVideos();
  } else {
    document.addEventListener('DOMContentLoaded', () => {
      observer.observe(document.body, { childList: true, subtree: true });
      scanForVideos();
    });
  }

  // Intercept SPA route changes (pushState, replaceState, popstate)
  const originalPushState = history.pushState;
  history.pushState = function (...args) {
    const ret = originalPushState.apply(this, args);
    setTimeout(scanForVideos, 300);
    return ret;
  };

  const originalReplaceState = history.replaceState;
  history.replaceState = function (...args) {
    const ret = originalReplaceState.apply(this, args);
    setTimeout(scanForVideos, 300);
    return ret;
  };

  window.addEventListener('popstate', () => {
    setTimeout(scanForVideos, 300);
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
