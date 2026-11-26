import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { render, screen, act, fireEvent } from '@testing-library/react';
import App from '../App';
import { DownloadList } from '../components/downloads/DownloadList';
import { useFluxaStore } from '../store/useFluxaStore';
import { setCoreClient } from '../lib/coreClient';
import { MockCoreClient } from '../lib/mockCoreClient';
import { DownloadItem } from '../lib/types.gen';

function makeTestItem(
  id: string,
  status: DownloadItem['status'],
  categoryId = 'cat-compressed',
  queueId = 'queue-main'
): DownloadItem {
  return {
    id,
    url: `https://example.com/${id}.bin`,
    final_url: `https://example.com/${id}.bin`,
    mirrors: [],
    file_name: `${id}.bin`,
    dir: 'C:\\Downloads',
    size: 10_000_000,
    downloaded: 2_000_000,
    status,
    kind: 'https',
    mode: 'segmented',
    category_id: categoryId,
    queue_id: queueId,
    max_connections: 8,
    speed_limit_bps: null,
    speed_bps: 1_000_000,
    error: null,
    created_at: Date.now(),
    headers: {},
    segments: [],
    post_action: { type: 'none' },
    tags: [],
    rating: 0,
    notes: '',
  };
}

describe('Sidebar filter stability and DownloadList render stability', () => {
  let mockClient: MockCoreClient;

  beforeEach(async () => {
    (window as any).__downloadListRenderCount = 0;
    mockClient = new MockCoreClient();
    setCoreClient(mockClient);
    useFluxaStore.setState({ initialized: false });
    await useFluxaStore.getState().init();

    const dls: Record<string, DownloadItem> = {
      'dl-1': makeTestItem('dl-1', 'downloading', 'cat-compressed', 'queue-main'),
      'dl-2': makeTestItem('dl-2', 'queued', 'cat-compressed', 'queue-main'),
      'dl-3': makeTestItem('dl-3', 'completed', 'cat-documents', 'queue-main'),
      'dl-4': makeTestItem('dl-4', 'failed', 'cat-video', 'queue-main'),
    };
    useFluxaStore.setState({
      downloads: dls,
      downloadIds: ['dl-1', 'dl-2', 'dl-3', 'dl-4'],
      activeFilter: { type: 'all' },
      searchQuery: '',
      sidebarCollapsed: false,
    });
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  it('(c) DownloadList does NOT re-render on progress batches under a non-all filter', async () => {
    useFluxaStore.setState({
      activeFilter: { type: 'status', status: 'downloading' },
    });

    render(<DownloadList />);
    const initialRenders = (window as any).__downloadListRenderCount;
    expect(initialRenders).toBeGreaterThan(0);

    // Dispatch 5 progress batches altering downloaded and speed for dl-1 (status and IDs stay identical)
    for (let i = 1; i <= 5; i++) {
      await act(async () => {
        useFluxaStore.setState((s) => ({
          downloads: {
            ...s.downloads,
            'dl-1': {
              ...s.downloads['dl-1'],
              downloaded: 2_000_000 + i * 100_000,
              speed_bps: 1_500_000,
            },
          },
        }));
      });
    }

    // On old code, DownloadList re-renders on EVERY progress batch!
    expect((window as any).__downloadListRenderCount).toBe(initialRenders);
  });

  it('(a) clicking each sidebar item while dispatching progress_batch events produces no errors and non-empty view', async () => {
    const errorSpy = vi.spyOn(console, 'error').mockImplementation(() => {});
    const warnSpy = vi.spyOn(console, 'warn').mockImplementation(() => {});

    render(<App />);

    const sidebarTitles = [
      'All Downloads',
      'Downloading',
      'Queued',
      'Completed',
      'Failed',
      'Compressed',
      'Main Queue',
    ];

    // Simulate 5 Hz progress events for 2s (10 ticks, 200ms apart)
    for (let tick = 0; tick < 10; tick++) {
      const titleToClick = sidebarTitles[tick % sidebarTitles.length];
      const btn = screen.getByTitle(titleToClick);
      await act(async () => {
        fireEvent.click(btn);
      });

      // Dispatch progress batch at 5 Hz
      await act(async () => {
        useFluxaStore.setState((s) => ({
          downloads: {
            ...s.downloads,
            'dl-1': {
              ...s.downloads['dl-1'],
              downloaded: 2_000_000 + tick * 50_000,
              speed_bps: 1_200_000,
            },
          },
        }));
      });

      // Assert main area is never empty (either has virtual list container or empty card)
      const hasRowsOrEmptyCard =
        document.querySelector('[data-testid="virtual-download-list"]') !== null ||
        document.querySelector('[data-testid^="download-row"]') !== null ||
        screen.queryByText(/no downloads in this view/i) !== null;

      expect(hasRowsOrEmptyCard).toBe(true);
    }

    // Assert no "Maximum update depth exceeded" errors
    const errorMessages = errorSpy.mock.calls.map((c) => c.join(' ')).join('\n');
    const warnMessages = warnSpy.mock.calls.map((c) => c.join(' ')).join('\n');

    expect(errorMessages).not.toContain('Maximum update depth exceeded');
    expect(warnMessages).not.toContain('Maximum update depth exceeded');
  });
});
