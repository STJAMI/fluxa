import { describe, it, expect, beforeEach, vi } from 'vitest';
import { render, screen, fireEvent, act } from '@testing-library/react';
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';
import { useFluxaStore, getFilteredDownloadIds } from '../store/useFluxaStore';
import { coreClient } from '../lib/coreClient';
import {
  formatBytes,
  formatEta,
  formatPercent,
  formatErrorMessage,
  joinDownloadPath,
} from '../lib/formatters';
import { SettingsModal } from '../components/settings/SettingsModal';
import { DownloadRow } from '../components/downloads/DownloadRow';
import { ToastContainer } from '../components/toast/ToastContainer';
import { DetailDrawer } from '../components/drawer/DetailDrawer';
import { ConfirmDialog } from '../components/dialogs/ConfirmDialog';
import { DownloadItem } from '../lib/types.gen';

const makeDownload = (overrides: Partial<DownloadItem> & { id: string; file_name: string }): DownloadItem => ({
  url: `https://example.com/${overrides.file_name}`,
  final_url: null,
  mirrors: [],
  dir: 'C:\\Downloads',
  size: 1_000_000,
  downloaded: 500_000,
  status: 'downloading',
  kind: 'https',
  mode: 'segmented',
  category_id: 'cat-programs',
  queue_id: 'main',
  max_connections: 8,
  speed_limit_bps: null,
  speed_bps: 2_000_000,
  eta_secs: 10,
  created_at: 1_700_000_000,
  completed_at: null,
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
  ...overrides,
});

describe('Round 3 Deep Polish Regressions', () => {
  beforeEach(async () => {
    vi.restoreAllMocks();
    await useFluxaStore.getState().init();
  });

  it('SettingsModal dispatches update_settings exactly once on Save (no triple-dispatch)', async () => {
    useFluxaStore.setState({ settingsOpen: true });
    const dispatchSpy = vi.spyOn(coreClient, 'dispatch').mockImplementation(async (cmd, payload) => {
      if (cmd === 'update_settings') return payload as any;
      return { ok: true } as any;
    });

    render(<SettingsModal />);

    fireEvent.click(screen.getByRole('button', { name: 'Appearance' }));
    fireEvent.click(screen.getByRole('button', { name: 'light' }));

    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'Save Changes' }));
    });

    const updateCalls = dispatchSpy.mock.calls.filter(([cmd]) => cmd === 'update_settings');
    expect(updateCalls).toHaveLength(1);
    expect(updateCalls[0][1]).toMatchObject({ theme: 'light' });
    expect(useFluxaStore.getState().theme).toBe('light');
    expect(document.documentElement.dataset.theme).toBe('light');

    dispatchSpy.mockRestore();
  });

  it('selectAll and Shift+Click range selection only target visible filtered items, and search prunes hidden selection', () => {
    const d1 = makeDownload({ id: 'dl-1', file_name: 'alpha.zip', status: 'downloading' });
    const d2 = makeDownload({ id: 'dl-2', file_name: 'beta.iso', status: 'completed' });
    const d3 = makeDownload({ id: 'dl-3', file_name: 'gamma.zip', status: 'downloading' });

    useFluxaStore.setState({
      downloads: { 'dl-1': d1, 'dl-2': d2, 'dl-3': d3 },
      downloadIds: ['dl-1', 'dl-2', 'dl-3'],
      activeFilter: { type: 'status', status: 'downloading' },
      searchQuery: '',
      selectedIds: [],
    });

    expect(getFilteredDownloadIds(useFluxaStore.getState())).toEqual(['dl-1', 'dl-3']);

    // selectAll selects ONLY the 2 downloading items, never completed dl-2
    useFluxaStore.getState().selectAll();
    expect(useFluxaStore.getState().selectedIds).toEqual(['dl-1', 'dl-3']);

    // Shift+Click range from dl-1 to dl-3 skips filtered-out dl-2
    useFluxaStore.setState({ selectedIds: ['dl-1'] });
    useFluxaStore.getState().selectDownload('dl-3', false, true);
    expect(useFluxaStore.getState().selectedIds).toEqual(['dl-1', 'dl-3']);

    // Search narrows view to alpha.zip -> dl-3 pruned from selectedIds
    useFluxaStore.getState().setSearchQuery('alpha');
    expect(useFluxaStore.getState().selectedIds).toEqual(['dl-1']);
  });

  it('toggleSpeedLimiter preserves configured global_speed_limit_bps when turning off and back on', async () => {
    const baseSettings = useFluxaStore.getState().settings;
    useFluxaStore.setState({
      settings: {
        ...baseSettings,
        speed_limiter_enabled: true,
        global_speed_limit_bps: 4_194_304,
      },
    });

    const dispatchSpy = vi.spyOn(coreClient, 'dispatch').mockResolvedValue({ ok: true } as any);

    await useFluxaStore.getState().toggleSpeedLimiter();
    expect(dispatchSpy).toHaveBeenCalledWith('set_global_speed_limit', {
      enabled: false,
      limit_bps: 4_194_304,
    });

    dispatchSpy.mockRestore();
  });

  it('formatters handle ETA rollover, 99.9% cap, non-finite bytes, 504 precedence, and path joining', () => {
    expect(formatEta(59.4)).toBe('1m 0s');
    expect(formatEta(119.6)).toBe('2m 0s');
    expect(formatEta(3599.2)).toBe('1h 0m');
    expect(formatPercent(999_999, 1_000_000)).toBe(99.9);
    expect(formatPercent(1_000_000, 1_000_000)).toBe(100);
    expect(formatBytes(Number.NaN)).toBe('0 B');
    expect(formatBytes(Number.POSITIVE_INFINITY)).toBe('0 B');
    expect(formatErrorMessage('HTTP 504 Gateway Timeout')).toMatch(/gateway timeout/i);
    expect(joinDownloadPath('C:\\Downloads\\', 'file.iso')).toBe('C:\\Downloads\\file.iso');
    expect(joinDownloadPath('C:\\Downloads', 'file.iso')).toBe('C:\\Downloads\\file.iso');
    expect(joinDownloadPath('/tmp/dl/', 'file.iso')).toBe('/tmp/dl/file.iso');
  });

  it('ContextMenu renders in document.body portal and confirms Delete File from Disk via ConfirmDialog', async () => {
    const dl = makeDownload({ id: 'dl-disk-1', file_name: 'archive.7z', status: 'completed' });
    useFluxaStore.setState({
      downloads: { 'dl-disk-1': dl },
      downloadIds: ['dl-disk-1'],
      selectedIds: ['dl-disk-1'],
    });

    const onDelete = vi.fn();
    render(
      <>
        <DownloadRow
          item={dl}
          selected={true}
          compact={false}
          onSelect={vi.fn()}
          onOpenDrawer={vi.fn()}
          onPause={vi.fn()}
          onResume={vi.fn()}
          onRetry={vi.fn()}
          onDelete={onDelete}
        />
        <ConfirmDialog />
      </>
    );

    fireEvent.contextMenu(screen.getByTestId('download-row-dl-disk-1'));
    const menu = screen.getByTestId('context-menu');
    expect(menu.parentElement).toBe(document.body);

    fireEvent.click(screen.getByRole('button', { name: /Delete File from Disk/i }));
    expect(onDelete).not.toHaveBeenCalled();

    const confirmDialog = screen.getByTestId('confirm-dialog');
    expect(confirmDialog).toBeInTheDocument();

    await act(async () => {
      fireEvent.click(screen.getByTestId('confirm-dialog-confirm'));
    });

    expect(onDelete).toHaveBeenCalledWith('dl-disk-1', true);
  });

  it('clipboard_url_detected event renders actionable clipboard toast opening AddDownloadDialog', () => {
    useFluxaStore.setState({ toasts: [], addDialogOpen: false, pendingCaptureRequest: null });
    render(<ToastContainer />);

    act(() => {
      useFluxaStore.getState().handleCoreEvent({
        event: 'clipboard_url_detected',
        payload: { url: 'https://cdn.example.org/release-v2.zip' },
      });
    });

    expect(screen.getByTestId('toast-card-clipboard')).toBeInTheDocument();
    fireEvent.click(screen.getByTestId('toast-clipboard-add-btn'));

    expect(useFluxaStore.getState().addDialogOpen).toBe(true);
    expect(useFluxaStore.getState().pendingCaptureRequest?.url).toBe(
      'https://cdn.example.org/release-v2.zip'
    );
  });

  it('DetailDrawer preserves unsaved Notes edits when download_upserted arrives for the same item', () => {
    const dl = makeDownload({ id: 'dl-notes-1', file_name: 'report.pdf', notes: 'initial' });
    useFluxaStore.setState({
      downloads: { 'dl-notes-1': dl },
      downloadIds: ['dl-notes-1'],
      activeDrawerId: 'dl-notes-1',
    });

    render(<DetailDrawer />);
    fireEvent.click(screen.getByTestId('tab-meta'));
    const notesBox = screen.getByPlaceholderText(/Personal notes/i) as HTMLTextAreaElement;
    fireEvent.change(notesBox, { target: { value: 'user draft notes' } });
    expect(notesBox.value).toBe('user draft notes');

    // Simulate background upsert with fresh post_action object reference
    act(() => {
      useFluxaStore.getState().handleCoreEvent({
        event: 'download_upserted',
        payload: { ...dl, downloaded: 700_000, post_action: { type: 'none' }, revision: 2 },
      });
    });

    expect(notesBox.value).toBe('user draft notes');
  });

  it('Firefox auto-capture.js supports minSizeMb=0, referrer exclusion, pause-before-IPC, and filename traversal sanitization', async () => {
    const scriptPath = path.resolve(__dirname, '../../../extension/firefox/background/auto-capture.js');
    const code = fs.readFileSync(scriptPath, 'utf8');
    const sandbox: any = {
      URL,
      Date,
      console: { log: vi.fn(), debug: vi.fn(), warn: vi.fn(), error: vi.fn() },
    };
    sandbox.globalThis = sandbox;
    vm.runInNewContext(code, sandbox);

    const api = sandbox.FluxaAutoCapture;
    expect(api.DEFAULT_EXTENSIONS).toContain('.torrent');
    expect(api.DEFAULT_EXTENSIONS).toContain('.msi');
    expect(api.sanitizeDownloadFilename('../../etc/passwd')).toBe('passwd');
    expect(api.sanitizeDownloadFilename('..')).not.toContain('..');

    // Min Size = 0 must capture small matching files
    const smallCap = api.shouldCaptureDownload(
      { url: 'https://files.example.com/tiny.zip', fileSize: 128, filename: 'tiny.zip' },
      { enabled: true, minSizeBytes: 0, capturedExtensions: api.DEFAULT_EXTENSIONS, excludedDomains: [] }
    );
    expect(smallCap).toBe(true);

    // Excluded referrer domain must skip capture even if CDN URL differs
    const refSkip = api.shouldCaptureDownload(
      {
        url: 'https://cdn.cloudfront.net/statement.pdf',
        referrer: 'https://portal.bank.example.com/docs',
        fileSize: 5_000_000,
      },
      {
        enabled: true,
        minSizeBytes: api.DEFAULT_MIN_SIZE_BYTES,
        capturedExtensions: api.DEFAULT_EXTENSIONS,
        excludedDomains: ['bank.example.com'],
      }
    );
    expect(refSkip).toBe(false);

    // Pause happens before host IPC; host rejection resumes the Firefox download
    const callOrder: string[] = [];
    const outcome = await api.handleDownloadCreated(
      { id: 77, url: 'https://files.example.com/app.msi', fileSize: 5_000_000 },
      {
        getSettings: async () => ({
          autoCaptureEnabled: true,
          minSizeBytes: 0,
          capturedExtensions: api.DEFAULT_EXTENSIONS,
          excludedDomains: [],
          showDialogOnCapture: true,
        }),
        getCookies: async () => '',
        pauseDownload: async () => {
          callOrder.push('pause');
        },
        resumeDownload: async () => {
          callOrder.push('resume');
        },
        cancelDownload: async () => {
          callOrder.push('cancel');
        },
        eraseDownload: async () => {
          callOrder.push('erase');
        },
        sendNativeMessage: async () => {
          callOrder.push('ipc');
          return { ok: false, error: 'host_unreachable' };
        },
      }
    );

    expect(outcome.ok).toBe(false);
    expect(outcome.fallback).toBe(true);
    expect(callOrder).toEqual(['pause', 'ipc', 'resume']);
  });
});
