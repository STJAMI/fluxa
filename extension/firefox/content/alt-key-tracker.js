/**
 * Alt Key Tracker Content Script for Fluxa
 * When the user holds the Alt key while clicking a download link,
 * informs the background script to bypass auto-capture.
 */
(() => {
  let isAltPressed = false;

  window.addEventListener(
    'keydown',
    (e) => {
      if (e.key === 'Alt') {
        isAltPressed = true;
        try {
          chrome.runtime.sendMessage({ type: 'ALT_KEY_STATE', altKey: true });
        } catch {}
      }
    },
    true
  );

  window.addEventListener(
    'keyup',
    (e) => {
      if (e.key === 'Alt') {
        isAltPressed = false;
        try {
          chrome.runtime.sendMessage({ type: 'ALT_KEY_STATE', altKey: false });
        } catch {}
      }
    },
    true
  );

  function resetAltState() {
    if (isAltPressed) {
      isAltPressed = false;
      try {
        chrome.runtime.sendMessage({ type: 'ALT_KEY_STATE', altKey: false });
      } catch {}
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

  window.addEventListener(
    'click',
    (e) => {
      if (e.altKey || isAltPressed) {
        try {
          chrome.runtime.sendMessage({
            type: 'ALT_CLICK_REGISTERED',
            timestamp: Date.now(),
          });
        } catch {}
      }
    },
    true
  );
})();
