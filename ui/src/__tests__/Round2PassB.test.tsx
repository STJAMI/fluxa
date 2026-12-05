import { describe, it, expect, beforeEach, vi, afterEach } from 'vitest';
import { render, screen, fireEvent, waitFor, act } from '@testing-library/react';
import * as fs from 'fs';
import * as path from 'path';
import * as vm from 'vm';
import { DetailDrawer } from '../components/drawer/DetailDrawer';
import { SiteGrabberModal } from '../components/dialogs/SiteGrabberModal';
import { AddDownloadDialog } from '../components/dialogs/AddDownloadDialog';
import { SettingsModal } from '../components/settings/SettingsModal';
import { useFluxaStore } from '../store/useFluxaStore';
import { coreClient } from '../lib/coreClient';
import { DownloadItem } from '../lib/types.gen';

const extensionDir = path.resolve(__dirname, '../../../extension/firefox');

const extensionJsFiles = [
  'background/auto-capture.js',
  'background/media-sniffer.js',
  'background/index.js',
  'content/alt-key-tracker.js',
  'content/video-button.js',
  'popup/popup.js',
];

function makeDownloadItem(overrides: Partial<DownloadItem>): DownloadItem {
  return {
    id: 'dl-1',
    url: 'https://example.com/file.zip',
    final_url: null,
    mirrors: [],
    file_name: 'file.zip',
    dir: 'C:\\Downloads',
    size: 1024,
    downloaded: 1024,
    status: 'completed',
    kind: 'http',
    mode: 'segmented',
    category_id: 'cat-compressed',
    queue_id: 'main',
    max_connections: 4,
    speed_limit_bps: null,
    speed_bps: 0,
    eta_secs: null,
    created_at: 1735689600,
    completed_at: 1735689660,
    referer: null,
    user_agent: null,
    headers: {},
    etag: null,
    last_modified: null,
    checksum_algo: null,
    expected_checksum: null,
    computed_checksum: null,
    error: null,
    segments: [],
    post_action: { type: 'none' },
    tags: [],
    rating: 0,
    notes: '',
    page_url: null,
    revision: 1,
    media_type: null,
    media_format_id: null,
    upload_speed_bps: null,
    peers: null,
    ...overrides,
  };
}

describe('Round 2 Pass B: Firefox Extension Compliance, Promise APIs & Domain Matching', () => {
  it('manifest.json has no UTF-8 BOM and declares AMO data_collection_permissions.required = ["none"]', () => {
    const manifestPath = path.join(extensionDir, 'manifest.json');
    const raw = fs.readFileSync(manifestPath);
    expect(raw[0] === 0xef && raw[1] === 0xbb && raw[2] === 0xbf).toBe(false);

    const parsed = JSON.parse(raw.toString('utf8'));
    expect(parsed.browser_specific_settings?.gecko?.data_collection_permissions?.required).toEqual([
      'none',
    ]);
  });

  it('extension JS files contain zero innerHTML/outerHTML/insertAdjacentHTML and zero ES module syntax', () => {
    for (const relPath of extensionJsFiles) {
      const code = fs.readFileSync(path.join(extensionDir, relPath), 'utf8');
      expect(code, `${relPath} must not use innerHTML`).not.toMatch(/\.innerHTML\b/);
      expect(code, `${relPath} must not use outerHTML`).not.toMatch(/\.outerHTML\b/);
      expect(code, `${relPath} must not use insertAdjacentHTML`).not.toMatch(
        /\.insertAdjacentHTML\b/
      );
      expect(code, `${relPath} must not use ES export`).not.toMatch(/^\s*export\b/m);
      expect(code, `${relPath} must not use ES import`).not.toMatch(/^\s*import\b/m);
    }
  });

  it('popup.js and video-button.js use Promise-based browser.* APIs without passing callbacks', async () => {
    const sentMessages: any[] = [];
    const strictFirefoxBrowser = {
      runtime: {
        sendMessage: function (msg: any) {
          if (arguments.length > 1) {
            throw new Error('Firefox browser.runtime.sendMessage rejects callback arguments');
          }
          sentMessages.push(msg);
          if (msg.type === 'GET_STATUS') {
            return Promise.resolve({ coreRunning: true, hostVersion: '1.0.0' });
          }
          if (msg.type === 'GET_TAB_MEDIA') {
            return Promise.resolve({ items: [] });
          }
          return Promise.resolve({ ok: true });
        },
        onMessage: { addListener: () => {} },
      },
      storage: {
        local: {
          get: function (keys: any) {
            if (arguments.length > 1) {
              throw new Error('Firefox browser.storage.local.get rejects callback arguments');
            }
            return Promise.resolve(
              typeof keys === 'object' && keys !== null ? { ...keys } : {}
            );
          },
          set: function (_items: any) {
            if (arguments.length > 1) {
              throw new Error('Firefox browser.storage.local.set rejects callback arguments');
            }
            return Promise.resolve();
          },
        },
      },
      tabs: {
        query: function (_query: any) {
          if (arguments.length > 1) {
            throw new Error('Firefox browser.tabs.query rejects callback arguments');
          }
          return Promise.resolve([{ id: 7, url: 'https://example.com', title: 'Example' }]);
        },
      },
    };

    // Test popup.js helpers under strict Firefox browser.* mock
    const popupCode = fs.readFileSync(path.join(extensionDir, 'popup/popup.js'), 'utf8');
    const popupSandbox: Record<string, any> = {
      browser: strictFirefoxBrowser,
      console,
      Promise,
    };
    const popupCtx = vm.createContext(popupSandbox);
    new vm.Script(popupCode, { filename: 'popup/popup.js' }).runInContext(popupCtx);

    const status = await popupCtx.FluxaPopup.extSendMessage({ type: 'GET_STATUS' });
    expect(status).toEqual({ coreRunning: true, hostVersion: '1.0.0' });
    const stored = await popupCtx.FluxaPopup.extStorageGet({ autoCaptureEnabled: true });
    expect(stored).toEqual({ autoCaptureEnabled: true });
    const tabs = await popupCtx.FluxaPopup.extTabsQuery({ active: true, currentWindow: true });
    expect(tabs[0].id).toBe(7);

    // Test video-button.js helpers under strict Firefox browser.* mock
    const videoBtnCode = fs.readFileSync(
      path.join(extensionDir, 'content/video-button.js'),
      'utf8'
    );
    const videoModule: { exports: any } = { exports: {} };
    const videoSandbox: Record<string, any> = {
      browser: strictFirefoxBrowser,
      module: videoModule,
      console,
      Promise,
    };
    const videoCtx = vm.createContext(videoSandbox);
    new vm.Script(videoBtnCode, { filename: 'content/video-button.js' }).runInContext(videoCtx);

    const vbStorage = await videoModule.exports.queryExtensionStorage({
      showVideoButton: true,
    });
    expect(vbStorage).toEqual({ showVideoButton: true });
    const vbReply = await new Promise((resolve) =>
      videoModule.exports.sendExtensionMessage({ type: 'GET_TAB_MEDIA' }, resolve)
    );
    expect(vbReply).toEqual({ items: [] });
    expect(sentMessages.length).toBeGreaterThanOrEqual(2);
  });

  it('isSameSiteOrParentDomain rejects sibling multi-label PSL domains and accepts subdomains', () => {
    const bgCode = fs.readFileSync(path.join(extensionDir, 'background/index.js'), 'utf8');
    const noopEvent = { addListener: () => {} };
    const bgSandbox: Record<string, any> = {
      browser: {
        runtime: {
          onInstalled: noopEvent,
          onMessage: noopEvent,
          connectNative: () => ({ onMessage: noopEvent, onDisconnect: noopEvent, postMessage: () => {} }),
        },
        contextMenus: {
          removeAll: () => Promise.resolve(),
          create: () => {},
          onClicked: noopEvent,
        },
        downloads: { onCreated: noopEvent },
        webRequest: { onBeforeSendHeaders: noopEvent, onHeadersReceived: noopEvent },
        tabs: { onUpdated: noopEvent, onRemoved: noopEvent },
        storage: { local: { get: () => Promise.resolve({}), set: () => Promise.resolve() } },
      },
      URL,
      Set,
      Map,
      Promise,
      console,
      setTimeout,
      clearTimeout,
    };
    const bgCtx = vm.createContext(bgSandbox);
    new vm.Script(bgCode, { filename: 'background/index.js' }).runInContext(bgCtx);

    const { isSameSiteOrParentDomain } = bgCtx.FluxaBackground;
    expect(isSameSiteOrParentDomain('https://a.co.uk/file.zip', 'https://b.co.uk/page')).toBe(false);
    expect(isSameSiteOrParentDomain('https://a.github.io/app.zip', 'https://b.github.io/')).toBe(false);
    expect(isSameSiteOrParentDomain('https://sub.example.com/file.zip', 'https://example.com/page')).toBe(true);
    expect(isSameSiteOrParentDomain('https://cdn.a.co.uk/file.zip', 'https://a.co.uk/page')).toBe(true);
  });

  it('media-sniffer isYtdlpSupportedPage matches exact/subdomain hosts and rejects substring lookalikes', () => {
    const snifferCode = fs.readFileSync(
      path.join(extensionDir, 'background/media-sniffer.js'),
      'utf8'
    );
    const ctx = vm.createContext({ URL, Map, Set, console });
    new vm.Script(snifferCode, { filename: 'background/media-sniffer.js' }).runInContext(ctx);

    const { isYtdlpSupportedPage } = ctx.FluxaMediaSniffer;
    expect(isYtdlpSupportedPage('https://x.com/user/status/123')).toBe(true);
    expect(isYtdlpSupportedPage('https://mobile.x.com/user/status/123')).toBe(true);
    expect(isYtdlpSupportedPage('https://dropbox.com/s/abc/video.mp4')).toBe(false);
    expect(isYtdlpSupportedPage('https://netflix.com/watch/12345')).toBe(false);
    expect(isYtdlpSupportedPage('https://box.com/s/xyz')).toBe(false);
  });
});

describe('Round 2 Pass B: UI Hardening Regressions', () => {
  beforeEach(() => {
    vi.restoreAllMocks();
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  it('DetailDrawer ignores stale checksum response when switching items mid-computation', async () => {
    const itemA = makeDownloadItem({ id: 'dl-a', file_name: 'alpha.zip' });
    const itemB = makeDownloadItem({ id: 'dl-b', file_name: 'beta.zip' });

    useFluxaStore.setState({
      downloads: { [itemA.id]: itemA, [itemB.id]: itemB },
      selectedIds: [itemA.id],
      activeDrawerId: itemA.id,
    });

    let resolveChecksumA!: (val: { computed: string; verified: boolean | null }) => void;
    vi.spyOn(coreClient, 'dispatch').mockImplementation((cmd: any) => {
      if (cmd === 'verify_checksum') {
        return new Promise((resolve) => {
          resolveChecksumA = resolve;
        }) as any;
      }
      return Promise.resolve(undefined) as any;
    });

    render(<DetailDrawer />);

    fireEvent.click(screen.getByTestId('tab-checksum'));
    const computeBtn = screen.getByTestId('checksum-verify-btn');
    fireEvent.click(computeBtn);

    // Switch active download to itemB before itemA's checksum resolves
    act(() => {
      useFluxaStore.setState({ selectedIds: [itemB.id], activeDrawerId: itemB.id });
    });

    // Now resolve itemA's stale checksum
    await act(async () => {
      resolveChecksumA({ computed: 'deadbeef1234', verified: true });
      await Promise.resolve();
    });

    expect(screen.queryByText('deadbeef1234')).not.toBeInTheDocument();
  });

  it('SiteGrabberModal submits valid start_mode ("add_to_queue") and never start_immediately', async () => {
    useFluxaStore.setState({
      siteGrabberOpen: true,
      settings: {
        ...useFluxaStore.getState().settings,
        default_download_dir: 'C:\\Downloads',
      },
    });

    const addPayloads: any[] = [];
    vi.spyOn(coreClient, 'dispatch').mockImplementation((cmd: any, payload: any) => {
      if (cmd === 'preview_site_grabber') {
        return Promise.resolve([
          {
            url: 'https://example.com/archive.zip',
            file_name: 'archive.zip',
            extension: 'zip',
            category: 'Archives',
            depth: 1,
            source_page: 'https://example.com',
            selected: true,
          },
        ]) as any;
      }
      if (cmd === 'add_batch') {
        addPayloads.push(...(payload?.requests || []));
        return Promise.resolve([makeDownloadItem({})]) as any;
      }
      return Promise.resolve(undefined) as any;
    });

    render(<SiteGrabberModal />);

    fireEvent.change(screen.getByPlaceholderText(/https:\/\/example\.com\/releases/i), {
      target: { value: 'https://example.com/releases/' },
    });
    fireEvent.click(screen.getByTestId('grabber-scan-btn'));

    await waitFor(() => {
      expect(screen.getByText('archive.zip')).toBeInTheDocument();
    });

    fireEvent.click(screen.getByTestId('grabber-add-selected-btn'));

    await waitFor(() => {
      expect(addPayloads.length).toBe(1);
    });

    const submitted = addPayloads[0] as Record<string, any>;
    expect(submitted.start_mode).toBe('add_to_queue');
    expect(submitted).not.toHaveProperty('start_immediately');
  });

  it('AddDownloadDialog surfaces batch pattern expansion errors and rejects >5 MiB import files', async () => {
    useFluxaStore.setState({
      addDialogOpen: true,
      settings: {
        ...useFluxaStore.getState().settings,
        default_download_dir: 'C:\\Downloads',
        default_connections: 8,
      },
    });

    vi.spyOn(coreClient, 'dispatch').mockImplementation((cmd: any) => {
      if (cmd === 'expand_batch_pattern') {
        return Promise.reject(new Error('Cross-case range [Z-a] is not allowed')) as any;
      }
      return Promise.resolve(undefined) as any;
    });

    const { container } = render(<AddDownloadDialog />);

    fireEvent.click(screen.getByRole('button', { name: /Batch Pattern/i }));

    const patternInput = screen.getByTestId('batch-pattern-input');
    fireEvent.change(patternInput, {
      target: { value: 'https://example.com/[Z-a].zip' },
    });
    fireEvent.click(screen.getByTestId('batch-expand-btn'));

    await waitFor(() => {
      expect(screen.getByText(/Cross-case range \[Z-a\] is not allowed/i)).toBeInTheDocument();
    });

    // Oversized file (> 5 MiB) must be rejected before reading
    const fileInput = container.querySelector('input[type="file"]') as HTMLInputElement;
    expect(fileInput).toBeTruthy();

    const oversizedFile = new File(['x'], 'huge.txt', { type: 'text/plain' });
    Object.defineProperty(oversizedFile, 'size', { value: 6 * 1024 * 1024 });
    fireEvent.change(fileInput, { target: { files: [oversizedFile] } });

    await waitFor(() => {
      expect(screen.getByText(/exceeds the 5 MiB import size limit/i)).toBeInTheDocument();
    });
  });

  it('SettingsModal search keywords map sleep/queue -> General, antivirus/defender -> Notifications, conflict -> Advanced', () => {
    useFluxaStore.setState({ settingsOpen: true });

    render(<SettingsModal />);
    const searchInput = screen.getByPlaceholderText(/Search settings/i);

    fireEvent.change(searchInput, { target: { value: 'sleep' } });
    expect(screen.getByRole('button', { name: /General/i })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /Advanced/i })).not.toBeInTheDocument();

    fireEvent.change(searchInput, { target: { value: 'antivirus' } });
    expect(screen.getByRole('button', { name: /Notifications/i })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /General/i })).not.toBeInTheDocument();

    fireEvent.change(searchInput, { target: { value: 'defender' } });
    expect(screen.getByRole('button', { name: /Notifications/i })).toBeInTheDocument();

    fireEvent.change(searchInput, { target: { value: 'conflict' } });
    expect(screen.getByRole('button', { name: /Advanced/i })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /General/i })).not.toBeInTheDocument();

    fireEvent.change(searchInput, { target: { value: 'queue' } });
    expect(screen.getByRole('button', { name: /General/i })).toBeInTheDocument();
  });
});
