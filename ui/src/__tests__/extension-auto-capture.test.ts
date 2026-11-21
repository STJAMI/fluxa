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
});
