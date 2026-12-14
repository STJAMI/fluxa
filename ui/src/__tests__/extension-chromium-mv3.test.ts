// @ts-nocheck
import { describe, it, expect } from 'vitest';
import * as crypto from 'crypto';
import * as fs from 'fs';
import * as path from 'path';
import * as vm from 'vm';

const EXPECTED_CHROMIUM_ID = 'elfekgpegmoilplfnlbhonoieollpbcc';

function deriveChromiumIdFromPublicKeyB64(keyB64: string): string {
  const der = Buffer.from(keyB64, 'base64');
  const digest = crypto.createHash('sha256').update(der).digest();
  let id = '';
  for (let i = 0; i < 16; i++) {
    id += String.fromCharCode(97 + (digest[i] >> 4));
    id += String.fromCharCode(97 + (digest[i] & 0x0f));
  }
  return id;
}

function createMockChromiumServiceWorkerEnv(sharedSessionStore: Record<string, any> = {}) {
  const listeners: Record<string, Function[]> = {
    onMessage: [],
    onInstalled: [],
    onStartup: [],
    onHeadersReceived: [],
    onDeterminingFilename: [],
    onCreated: [],
    onContextMenuClicked: [],
    onTabUpdated: [],
    onTabRemoved: [],
  };

  const sentNativeMessages: any[] = [];
  const cancelledDownloads: number[] = [];
  const erasedDownloads: any[] = [];
  const createdMenus: any[] = [];
  let nativeReplyFactory: (msg: any) => any = () => ({ ok: true, download_id: 'dl-mv3-1' });
  let scriptResults: string[] = [];

  const chromeMock = {
    runtime: {
      id: EXPECTED_CHROMIUM_ID,
      lastError: null,
      getManifest: () => ({ manifest_version: 3, version: '1.1.0' }),
      onMessage: { addListener: (fn: Function) => listeners.onMessage.push(fn) },
      onInstalled: { addListener: (fn: Function) => listeners.onInstalled.push(fn) },
      onStartup: { addListener: (fn: Function) => listeners.onStartup.push(fn) },
      sendNativeMessage: (_host: string, msg: any, cb: Function) => {
        sentNativeMessages.push(msg);
        cb(nativeReplyFactory(msg));
      },
    },
    storage: {
      local: {
        get: (_keys: any, cb: Function) => cb({ autoCaptureEnabled: true, minSizeBytes: 1024 * 1024 }),
      },
      session: {
        get: (keys: any, cb?: Function) => {
          const out: Record<string, any> = {};
          const list = Array.isArray(keys) ? keys : keys ? [keys] : Object.keys(sharedSessionStore);
          for (const k of list) {
            if (k in sharedSessionStore) out[k] = JSON.parse(JSON.stringify(sharedSessionStore[k]));
          }
          if (typeof cb === 'function') {
            cb(out);
            return;
          }
          return Promise.resolve(out);
        },
        set: (items: Record<string, any>, cb?: Function) => {
          for (const [k, v] of Object.entries(items)) {
            sharedSessionStore[k] = JSON.parse(JSON.stringify(v));
          }
          if (typeof cb === 'function') {
            cb();
            return;
          }
          return Promise.resolve();
        },
      },
    },
    cookies: {
      getAll: (_query: any, cb: Function) => cb([{ name: 'sid', value: 'tok123', sameSite: 'lax' }]),
    },
    downloads: {
      onDeterminingFilename: { addListener: (fn: Function) => listeners.onDeterminingFilename.push(fn) },
      onCreated: { addListener: (fn: Function) => listeners.onCreated.push(fn) },
      cancel: (id: number, cb: Function) => {
        cancelledDownloads.push(id);
        cb();
      },
      erase: (q: any, cb: Function) => {
        erasedDownloads.push(q);
        cb();
      },
    },
    webRequest: {
      onHeadersReceived: { addListener: (fn: Function) => listeners.onHeadersReceived.push(fn) },
    },
    tabs: {
      query: (_q: any, cb: Function) => cb([]),
      onUpdated: { addListener: (fn: Function) => listeners.onTabUpdated.push(fn) },
      onRemoved: { addListener: (fn: Function) => listeners.onTabRemoved.push(fn) },
      onActivated: { addListener: () => {} },
    },
    windows: {
      onFocusChanged: { addListener: () => {} },
    },
    contextMenus: {
      removeAll: (cb: Function) => cb(),
      create: (item: any, cb?: Function) => {
        createdMenus.push(item);
        if (cb) cb();
      },
      onClicked: { addListener: (fn: Function) => listeners.onContextMenuClicked.push(fn) },
    },
    scripting: {
      executeScript: async ({ target, func }: any) => {
        expect(typeof func).toBe('function');
        expect(typeof target.tabId).toBe('number');
        return [{ result: scriptResults }];
      },
    },
  };

  const chromiumBgDir = path.resolve(__dirname, '../../../extension/chromium/background');
  const sandbox: Record<string, any> = {
    chrome: chromeMock,
    console,
    URL,
    URLSearchParams,
    Map,
    Set,
    Date,
    Math,
    Promise,
    setTimeout,
    clearTimeout,
    navigator: { userAgent: 'Mozilla/5.0 Chrome/130.0.0.0' },
  };
  // Service Workers expose globalThis & self, NOT window!
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;
  sandbox.importScripts = (...files: string[]) => {
    for (const file of files) {
      const code = fs.readFileSync(path.join(chromiumBgDir, file), 'utf8');
      new vm.Script(code, { filename: `chromium/background/${file}` }).runInContext(context);
    }
  };

  const context = vm.createContext(sandbox);
  const swCode = fs.readFileSync(path.join(chromiumBgDir, 'sw.js'), 'utf8');
  new vm.Script(swCode, { filename: 'chromium/background/sw.js' }).runInContext(context);

  return {
    context,
    listeners,
    sentNativeMessages,
    cancelledDownloads,
    erasedDownloads,
    createdMenus,
    setNativeReplyFactory: (fn: (msg: any) => any) => {
      nativeReplyFactory = fn;
    },
    setScriptResults: (urls: string[]) => {
      scriptResults = urls;
    },
  };
}

describe('Chromium Manifest V3 Extension (Chrome, Edge, Brave, Opera, Vivaldi)', () => {
  const chromiumDir = path.resolve(__dirname, '../../../extension/chromium');
  const firefoxDir = path.resolve(__dirname, '../../../extension/firefox');

  it('validates MV3 manifest.json: zero BOM, deterministic public key ID, permissions & host_permissions', () => {
    const manifestPath = path.join(chromiumDir, 'manifest.json');
    expect(fs.existsSync(manifestPath)).toBe(true);

    const rawBytes = fs.readFileSync(manifestPath);
    expect(rawBytes[0] === 0xef && rawBytes[1] === 0xbb && rawBytes[2] === 0xbf).toBe(false);

    const manifest = JSON.parse(rawBytes.toString('utf8'));
    expect(manifest.manifest_version).toBe(3);
    expect(manifest.minimum_chrome_version).toBe('109');
    expect(manifest.background?.service_worker).toBe('background/sw.js');
    expect(manifest.action?.default_popup).toBe('popup/popup.html');
    expect(manifest.browser_action).toBeUndefined();

    // Verify deterministic RSA public key hashes to the exact Rust CHROMIUM_EXTENSION_ID
    expect(typeof manifest.key).toBe('string');
    expect(deriveChromiumIdFromPublicKeyB64(manifest.key)).toBe(EXPECTED_CHROMIUM_ID);

    const requiredPerms = [
      'nativeMessaging',
      'downloads',
      'cookies',
      'webRequest',
      'storage',
      'activeTab',
      'contextMenus',
      'tabs',
      'scripting',
    ];
    for (const p of requiredPerms) {
      expect(manifest.permissions).toContain(p);
    }
    expect(manifest.host_permissions).toContain('http://*/*');
    expect(manifest.host_permissions).toContain('https://*/*');
  });

  it('keeps all 12 shared files byte-for-byte identical between extension/firefox and extension/chromium', () => {
    const sharedFiles = [
      'background/auto-capture.js',
      'background/media-sniffer.js',
      'background/index.js',
      'content/alt-key-tracker.js',
      'content/video-button.js',
      'popup/popup.html',
      'popup/popup.css',
      'popup/popup.js',
      'icons/icon-16.png',
      'icons/icon-32.png',
      'icons/icon-48.png',
      'icons/icon-128.png',
    ];

    for (const rel of sharedFiles) {
      const ffBytes = fs.readFileSync(path.join(firefoxDir, rel));
      const chBytes = fs.readFileSync(path.join(chromiumDir, rel));
      expect(chBytes.equals(ffBytes), `Drift detected in shared file: ${rel}`).toBe(true);
    }
  });

  it('compiles all Chromium JS files cleanly as classic scripts with zero ES module syntax or innerHTML', () => {
    const jsFiles = [
      'background/sw.js',
      'background/auto-capture.js',
      'background/media-sniffer.js',
      'background/index.js',
      'content/alt-key-tracker.js',
      'content/video-button.js',
      'popup/popup.js',
    ];

    for (const rel of jsFiles) {
      const code = fs.readFileSync(path.join(chromiumDir, rel), 'utf8');
      expect(code).not.toMatch(/^\s*export\s+/m);
      expect(code).not.toMatch(/^\s*import\s+/m);
      expect(code).not.toMatch(/\b(innerHTML|outerHTML|insertAdjacentHTML)\b/);
      expect(() => new vm.Script(code, { filename: rel })).not.toThrow();
    }
  });

  it('boots sw.js in a Service Worker sandbox (window === undefined) and persists sniffed media across SW restarts', async () => {
    const sessionStore: Record<string, any> = {};
    const sw1 = createMockChromiumServiceWorkerEnv(sessionStore);

    expect(sw1.context.window).toBeUndefined();
    expect(sw1.listeners.onHeadersReceived.length).toBe(1);
    expect(sw1.listeners.onDeterminingFilename.length).toBe(1);
    expect(sw1.listeners.onCreated.length).toBe(0); // Chromium uses onDeterminingFilename

    // Sniff an HLS stream in SW instance #1
    sw1.listeners.onHeadersReceived[0]({
      tabId: 77,
      method: 'GET',
      statusCode: 200,
      url: 'https://cdn.example.com/live/master.m3u8',
      responseHeaders: [{ name: 'Content-Type', value: 'application/vnd.apple.mpegurl' }],
    });

    // Wait a tick for async session write
    await new Promise((r) => setTimeout(r, 10));

    // Simulate MV3 Service Worker termination and cold wake in a fresh VM instance #2
    const sw2 = createMockChromiumServiceWorkerEnv(sessionStore);
    const mediaRes: any = await new Promise((resolve) => {
      const isAsync = sw2.listeners.onMessage[0](
        { type: 'GET_TAB_MEDIA', tabId: 77 },
        { id: EXPECTED_CHROMIUM_ID },
        resolve
      );
      if (!isAsync) {
        // Already resolved synchronously
      }
    });

    expect(mediaRes.ok).toBe(true);
    expect(mediaRes.items.length).toBe(1);
    expect(mediaRes.items[0].url).toBe('https://cdn.example.com/live/master.m3u8');
    expect(mediaRes.items[0].mediaType).toBe('hls');
  });

  it('captures Chromium downloads in onDeterminingFilename using finalUrl + filename, and falls back safely when host offline', async () => {
    const sw = createMockChromiumServiceWorkerEnv({});

    // 1. Successful capture (redirected URL with Content-Disposition filename)
    let suggestCalled = false;
    const ret = sw.listeners.onDeterminingFilename[0](
      {
        id: 501,
        url: 'https://github.com/STJAMI/fluxa/releases/latest/download/file',
        finalUrl: 'https://objects.githubusercontent.com/dl/release-payload.bin',
        filename: 'Fluxa_1.2.0_x64-setup.exe',
        fileSize: 10_000_000,
        mime: 'application/octet-stream',
        referrer: 'https://github.com/STJAMI/fluxa',
      },
      () => {
        suggestCalled = true;
      }
    );
    expect(ret).toBe(true);

    await new Promise((r) => setTimeout(r, 20));
    expect(suggestCalled).toBe(true);
    expect(sw.sentNativeMessages.length).toBe(1);
    expect(sw.sentNativeMessages[0].url).toBe('https://objects.githubusercontent.com/dl/release-payload.bin');
    expect(sw.sentNativeMessages[0].filename).toBe('Fluxa_1.2.0_x64-setup.exe');
    expect(sw.cancelledDownloads).toEqual([501]);
    expect(sw.erasedDownloads).toEqual([{ id: 501 }]);

    // 2. Host unreachable fallback -> calls suggest() and does NOT cancel/erase
    sw.setNativeReplyFactory(() => ({ ok: false, error: 'host_unreachable' }));
    let fallbackSuggested = false;
    sw.listeners.onDeterminingFilename[0](
      {
        id: 502,
        url: 'https://example.com/archive.zip',
        filename: 'archive.zip',
        fileSize: 5_000_000,
      },
      () => {
        fallbackSuggested = true;
      }
    );

    await new Promise((r) => setTimeout(r, 20));
    expect(fallbackSuggested).toBe(true);
    expect(sw.cancelledDownloads).toEqual([501]); // 502 NOT cancelled
    expect(sw.erasedDownloads).toEqual([{ id: 501 }]); // 502 NOT erased
  });

  it('uses chrome.scripting.executeScript for Download all links with Fluxa and isolates cross-site cookies', async () => {
    const sw = createMockChromiumServiceWorkerEnv({});
    sw.setScriptResults([
      'https://files.example.com/a.zip',
      'https://other-cdn.org/b.zip',
    ]);

    await sw.listeners.onContextMenuClicked[0](
      { menuItemId: 'fluxa-download-page' },
      { id: 12, url: 'https://example.com/downloads' }
    );

    expect(sw.sentNativeMessages.length).toBe(2);
    const sameSite = sw.sentNativeMessages.find((m) => m.urls.includes('https://files.example.com/a.zip'));
    const crossSite = sw.sentNativeMessages.find((m) => m.urls.includes('https://other-cdn.org/b.zip'));
    expect(sameSite.cookies).toBe('sid=tok123');
    expect(crossSite.cookies).toBeUndefined();
  });
});
