/**
 * Alt Key Tracker Content Script for Fluxa
 * When the user holds the Alt key while clicking or activating a download link,
 * informs the background script to bypass auto-capture.
 */
(() => {
  const api = typeof browser !== 'undefined' ? browser : (typeof chrome !== 'undefined' ? chrome : null);
  let isAltPressed = false;

  function fireAltMessage(payload) {
    if (!api || !api.runtime || !api.runtime.sendMessage) return;
    try {
      if (typeof browser !== 'undefined' && browser) {
        const maybePromise = api.runtime.sendMessage(payload);
        if (maybePromise && typeof maybePromise.catch === 'function') {
          maybePromise.catch(() => {});
        }
      } else {
        api.runtime.sendMessage(payload, () => {
          if (api.runtime) void api.runtime.lastError;
        });
      }
    } catch (e) {}
  }

  window.addEventListener(
    'keydown',
    (e) => {
      if (e.key === 'Alt') {
        if (e.repeat || isAltPressed) return;
        isAltPressed = true;
        fireAltMessage({ type: 'ALT_KEY_STATE', altKey: true });
      } else if (e.key === 'Enter' && (e.altKey || isAltPressed)) {
        fireAltMessage({
          type: 'ALT_CLICK_REGISTERED',
          timestamp: Date.now(),
        });
      }
    },
    true
  );

  window.addEventListener(
    'keyup',
    (e) => {
      if (e.key === 'Alt') {
        isAltPressed = false;
        fireAltMessage({ type: 'ALT_KEY_STATE', altKey: false });
      }
    },
    true
  );

  function resetAltState() {
    if (isAltPressed) {
      isAltPressed = false;
      fireAltMessage({ type: 'ALT_KEY_STATE', altKey: false });
    }
  }

  // Immediately clear Alt-held state on window blur or visibility change (e.g. Alt+Tab)
  window.addEventListener('blur', resetAltState, true);
  document.addEventListener(
    'visibilitychange',
    () => {
      if (document.hidden) {
        resetAltState();
      }
    },
    true
  );

  function handleAltActivation(e) {
    if (e.altKey || isAltPressed) {
      fireAltMessage({
        type: 'ALT_CLICK_REGISTERED',
        timestamp: Date.now(),
      });
    }
  }

  window.addEventListener('mousedown', handleAltActivation, true);
  window.addEventListener('click', handleAltActivation, true);
})();
