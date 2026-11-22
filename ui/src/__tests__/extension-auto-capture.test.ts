// @ts-nocheck
import { describe, it, expect } from 'vitest';
import * as fs from 'fs';
import * as path from 'path';

// Import the auto-capture module from extension/firefox/background/auto-capture.js
// @ts-ignore
import {
  shouldCaptureDownload,
  serializeCookies,
  DEFAULT_EXTENSIONS,
  DEFAULT_MIN_SIZE_BYTES,
  isDomainExcluded,
  isDownloadableMimeType,
  handleDownloadCreated,
  isAltBypassActive,
} from '../../../extension/firefox/background/auto-capture.js';

describe('Firefox Extension Auto-Capture Unit Tests', () => {
  it('correctly checks default file extensions and exclusions', () => {
    expect(DEFAULT_EXTENSIONS).toContain('.zip');
    expect(DEFAULT_EXTENSIONS).toContain('.exe');
    expect(DEFAULT_EXTENSIONS).toContain('.iso');
    expect(DEFAULT_EXTENSIONS).toContain('.mp4');
    expect(DEFAULT_EXTENSIONS).toContain('.pdf');

    expect(DEFAULT_MIN_SIZE_BYTES).toBe(1024 * 1024);
  });

  it('evaluates shouldCaptureDownload for file extensions and sizes', () => {
    const defaultOptions = {
      enabled: true,
      minSizeBytes: 1024 * 1024, // 1 MB
      capturedExtensions: DEFAULT_EXTENSIONS,
      excludedDomains: ['bank.example.com'],
      altKeyHeld: false,
    };

    // 1. Matched extension, size >= 1MB -> Capture
    const zipDownload = {
      url: 'https://example.com/file.zip',
      filename: 'file.zip',
      fileSize: 5 * 1024 * 1024,
    };
    expect(shouldCaptureDownload(zipDownload, defaultOptions)).toBe(true);

    // 2. Matched extension but size < 1MB -> Do not capture
    const smallZip = {
      url: 'https://example.com/small.zip',
      filename: 'small.zip',
      fileSize: 500 * 1024,
    };
    expect(shouldCaptureDownload(smallZip, defaultOptions)).toBe(false);

    // 3. Matched extension with unknown size (-1 or 0) -> Capture (server may omit Content-Length)
    const unknownSize = {
      url: 'https://example.com/archive.iso',
      filename: 'archive.iso',
      fileSize: 0,
    };
    expect(shouldCaptureDownload(unknownSize, defaultOptions)).toBe(true);

    // 4. Excluded domain -> Do not capture
    const excludedDomain = {
      url: 'https://bank.example.com/statements.pdf',
      filename: 'statements.pdf',
      fileSize: 2 * 1024 * 1024,
    };
    expect(shouldCaptureDownload(excludedDomain, defaultOptions)).toBe(false);

    // 5. Alt-key bypass active -> Do not capture
    expect(
      shouldCaptureDownload(zipDownload, { ...defaultOptions, altKeyHeld: true })
    ).toBe(false);

    // 6. Non-downloadable schemes -> Do not capture
    const blobDownload = {
      url: 'blob:https://example.com/uuid',
      filename: 'file.zip',
      fileSize: 5 * 1024 * 1024,
    };
    expect(shouldCaptureDownload(blobDownload, defaultOptions)).toBe(false);

    // 7. Auto-capture disabled in settings -> Do not capture
    expect(
      shouldCaptureDownload(zipDownload, { ...defaultOptions, enabled: false })
    ).toBe(false);

    // 8. Firefox downloads.onCreated with unknown fileSize (-1), no file extension in URL, but binary MIME type -> MUST CAPTURE
    const firefoxRangeDownload = {
      url: 'http://127.0.0.1:8099/range/50000001',
      filename: '',
      fileSize: -1,
      mime: 'application/octet-stream',
    };
    expect(shouldCaptureDownload(firefoxRangeDownload, defaultOptions)).toBe(true);

    // 9. Firefox downloads.onCreated with url containing extension, but filename empty and fileSize -1 -> MUST CAPTURE
    const firefoxZipUnknownSize = {
      url: 'https://download.thinkbroadband.com/100MB.zip',
      filename: '',
      fileSize: -1,
    };
    expect(shouldCaptureDownload(firefoxZipUnknownSize, defaultOptions)).toBe(true);
  });

  it('checks domain exclusion matching including subdomains', () => {
    const list = ['example.com', 'internal.corp'];
    expect(isDomainExcluded('example.com', list)).toBe(true);
    expect(isDomainExcluded('download.example.com', list)).toBe(true);
    expect(isDomainExcluded('sub.deep.internal.corp', list)).toBe(true);
    expect(isDomainExcluded('other-example.com', list)).toBe(false);
    expect(isDomainExcluded('google.com', list)).toBe(false);
  });

  it('serializes cookies to standard Cookie header string', () => {
    const cookies = [
      { name: 'session_id', value: 'abc123xyz' },
      { name: 'theme', value: 'dark' },
    ];
    expect(serializeCookies(cookies)).toBe('session_id=abc123xyz; theme=dark');
    expect(serializeCookies([])).toBe('');
    expect(serializeCookies(null as any)).toBe('');
  });

  it('identifies downloadable MIME types accurately', () => {
    expect(isDownloadableMimeType('application/octet-stream')).toBe(true);
    expect(isDownloadableMimeType('application/zip')).toBe(true);
    expect(isDownloadableMimeType('application/pdf')).toBe(true);
    expect(isDownloadableMimeType('video/mp4')).toBe(true);
    expect(isDownloadableMimeType('audio/mpeg')).toBe(true);
    expect(isDownloadableMimeType('application/octet-stream; charset=utf-8')).toBe(true);

    expect(isDownloadableMimeType('text/html')).toBe(false);
    expect(isDownloadableMimeType('application/javascript')).toBe(false);
    expect(isDownloadableMimeType('image/png')).toBe(false);
  });

  it('orchestrates handleDownloadCreated with host handoff, cancellation and fallback', async () => {
    let cancelledId: number | null = null;
    let erasedId: number | null = null;
    let sentPayload: any = null;

    const mockDeps = {
      getSettings: async () => ({
        autoCaptureEnabled: true,
        minSizeBytes: 1024 * 1024,
        capturedExtensions: DEFAULT_EXTENSIONS,
        excludedDomains: [],
      }),
      getCookies: async () => 'session=123',
      sendNativeMessage: async (payload: any) => {
        sentPayload = payload;
        return { ok: true, download_id: 'dl-test-uuid' };
      },
      cancelDownload: async (id: number) => {
        cancelledId = id;
      },
      eraseDownload: async (opts: any) => {
        erasedId = opts.id;
      },
      isAltHeld: () => false,
    };

    const downloadItem = {
      id: 99,
      url: 'http://127.0.0.1:8099/range/50000001',
      filename: '50000001.part',
      fileSize: -1,
      mime: 'application/octet-stream',
      referrer: 'http://127.0.0.1:8099/',
      cookieStoreId: 'default',
    };

    // 1. Success handoff
    const result = await handleDownloadCreated(downloadItem, mockDeps);
    expect(result.captured).toBe(true);
    expect(result.ok).toBe(true);
    expect(sentPayload.url).toBe('http://127.0.0.1:8099/range/50000001');
    expect(sentPayload.filename).toBe('50000001'); // Stripped .part
    expect(sentPayload.cookies).toBe('session=123');
    expect(cancelledId).toBe(99);
    expect(erasedId).toBe(99);

    // 2. Safe fallback when host is unreachable or returns error
    cancelledId = null;
    erasedId = null;
    const failingDeps = {
      ...mockDeps,
      sendNativeMessage: async () => ({ ok: false, error: 'host_unreachable' }),
    };

    const fallbackResult = await handleDownloadCreated(downloadItem, failingDeps);
    expect(fallbackResult.captured).toBe(true);
    expect(fallbackResult.ok).toBe(false);
    expect(fallbackResult.fallback).toBe(true);
    // MUST NOT cancel or erase browser download on host failure!
    expect(cancelledId).toBeNull();
    expect(erasedId).toBeNull();
  });

  it('auto-capture payload defaults to show_dialog: true, auto_start: false and respects showDialogOnCapture: false', async () => {
    let sentPayload: any = null;
    const downloadItem = {
      id: 101,
      url: 'https://example.com/archive.zip',
      filename: 'archive.zip',
      fileSize: 2048576,
    };

    // 1. Default settings (showDialogOnCapture undefined or omitted) -> show_dialog: true, auto_start: false
    const defaultDeps = {
      getSettings: async () => ({
        autoCaptureEnabled: true,
        minSizeBytes: 1024,
        capturedExtensions: DEFAULT_EXTENSIONS,
        excludedDomains: [],
      }),
      sendNativeMessage: async (payload: any) => {
        sentPayload = payload;
        return { ok: true, download_id: 'dl-1' };
      },
      cancelDownload: async () => {},
      eraseDownload: async () => {},
      isAltHeld: () => false,
    };
    await handleDownloadCreated(downloadItem, defaultDeps);
    expect(sentPayload).not.toBeNull();
    expect(sentPayload.show_dialog).toBe(true);
    expect(sentPayload.auto_start).toBe(false);

    // 2. Explicit showDialogOnCapture: false -> show_dialog: false, auto_start: true
    sentPayload = null;
    const silentDeps = {
      getSettings: async () => ({
        autoCaptureEnabled: true,
        minSizeBytes: 1024,
        capturedExtensions: DEFAULT_EXTENSIONS,
        excludedDomains: [],
        showDialogOnCapture: false,
      }),
      sendNativeMessage: async (payload: any) => {
        sentPayload = payload;
        return { ok: true, download_id: 'dl-2' };
      },
      cancelDownload: async () => {},
      eraseDownload: async () => {},
      isAltHeld: () => false,
    };
    await handleDownloadCreated(downloadItem, silentDeps);
    expect(sentPayload).not.toBeNull();
    expect(sentPayload.show_dialog).toBe(false);
    expect(sentPayload.auto_start).toBe(true);
  });

  it('validates manifest.json integrity: no UTF-8 BOM, valid JSON, gecko.id, permissions', () => {
    const manifestPath = path.resolve(__dirname, '../../../extension/firefox/manifest.json');
    expect(fs.existsSync(manifestPath)).toBe(true);

    const rawBytes = fs.readFileSync(manifestPath);
    // CRITICAL: No UTF-8 BOM
    expect(rawBytes[0] === 0xef && rawBytes[1] === 0xbb && rawBytes[2] === 0xbf).toBe(false);

    const manifest = JSON.parse(rawBytes.toString('utf-8'));
    expect(manifest.manifest_version).toBe(2);
    expect(manifest.browser_specific_settings?.gecko?.id).toBe('fluxa-extension@fluxa.app');

    const requiredPermissions = [
      'nativeMessaging',
      'downloads',
      'cookies',
      'webRequest',
      'storage',
      'activeTab',
      'contextMenus',
      'tabs',
      '<all_urls>',
    ];
    for (const perm of requiredPermissions) {
      expect(manifest.permissions).toContain(perm);
    }
  });

  it('prevents Alt-key bypass from getting permanently stuck on Alt+Tab and expires stale Alt state', () => {
    const downloadItem = {
      url: 'https://download.thinkbroadband.com/100MB.zip',
      filename: '100MB.zip',
      fileSize: 100 * 1024 * 1024,
    };
    const defaultOptions = {
      enabled: true,
      minSizeBytes: 1024 * 1024,
      capturedExtensions: DEFAULT_EXTENSIONS,
      excludedDomains: [],
    };

    // Scenario A: User presses Alt -> window blur (Alt+Tab) resets isAltKeyPressed = false
    // Auto-capture MUST NOT be skipped!
    const altTabResetState = {
      isAltKeyPressed: false, // reset on window blur
      lastAltKeyDownTimestamp: Date.now() - 500,
      lastAltClickTimestamp: 0,
      now: Date.now(),
    };
    expect(isAltBypassActive(altTabResetState)).toBe(false);
    expect(shouldCaptureDownload(downloadItem, { ...defaultOptions, altKeyHeld: isAltBypassActive(altTabResetState) })).toBe(true);

    // Scenario B: User pressed Alt+Tab but blur was missed: isAltKeyPressed was left true,
    // but 3.5 seconds have elapsed without keyup. Stale keydown MUST expire!
    const staleAltState = {
      isAltKeyPressed: true,
      lastAltKeyDownTimestamp: Date.now() - 3500, // > 3 seconds ago
      lastAltClickTimestamp: 0,
      now: Date.now(),
    };
    expect(isAltBypassActive(staleAltState)).toBe(false);
    expect(shouldCaptureDownload(downloadItem, { ...defaultOptions, altKeyHeld: isAltBypassActive(staleAltState) })).toBe(true);

    // Scenario C: Fresh active Alt key held (< 3000 ms) -> Bypass active (do not capture)
    const freshAltState = {
      isAltKeyPressed: true,
      lastAltKeyDownTimestamp: Date.now() - 500,
      lastAltClickTimestamp: 0,
      now: Date.now(),
    };
    expect(isAltBypassActive(freshAltState)).toBe(true);
    expect(shouldCaptureDownload(downloadItem, { ...defaultOptions, altKeyHeld: isAltBypassActive(freshAltState) })).toBe(false);

    // Scenario D: Recent Alt+Click (< 2000 ms) -> Bypass active
    const recentAltClick = {
      isAltKeyPressed: false,
      lastAltKeyDownTimestamp: 0,
      lastAltClickTimestamp: Date.now() - 1000,
      now: Date.now(),
    };
    expect(isAltBypassActive(recentAltClick)).toBe(true);

    // Scenario E: Stale Alt+Click (> 2000 ms) -> Expired
    const staleAltClick = {
      isAltKeyPressed: false,
      lastAltKeyDownTimestamp: 0,
      lastAltClickTimestamp: Date.now() - 2500,
      now: Date.now(),
    };
    expect(isAltBypassActive(staleAltClick)).toBe(false);
  });
});
