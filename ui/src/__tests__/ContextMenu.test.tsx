import { describe, it, expect, beforeEach, vi } from 'vitest';
import { render, screen, fireEvent, act } from '@testing-library/react';
import { useFluxaStore } from '../store/useFluxaStore';
import { DownloadRow } from '../components/downloads/DownloadRow';
import { coreClient } from '../lib/coreClient';
import { DownloadItem } from '../lib/types.gen';

const makeItem = (id: string, name: string, queue_id = 'main', status: any = 'downloading'): DownloadItem => ({
  id,
  url: `https://example.com/${name}`,
  final_url: null,
  mirrors: [],
  file_name: name,
  dir: 'C:\\Downloads',
  size: 1000,
  downloaded: 500,
  status,
  kind: 'https',
  mode: 'segmented',
  category_id: 'programs',
  queue_id,
  max_connections: 4,
  speed_limit_bps: null,
  speed_bps: 1000,
  eta_secs: 5,
  created_at: 100,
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
});

describe('ContextMenu multi-select operations', () => {
  beforeEach(() => {
    vi.restoreAllMocks();
    useFluxaStore.setState({
      queues: [
        { id: 'main', name: 'Main Queue', max_parallel: 4, schedule_id: null, speed_limit_bps: null },
        { id: 'night', name: 'Night Queue', max_parallel: 2, schedule_id: null, speed_limit_bps: null },
      ],
      downloads: {
        'dl-1': makeItem('dl-1', 'file1.bin'),
        'dl-2': makeItem('dl-2', 'file2.bin'),
        'dl-3': makeItem('dl-3', 'file3.bin'),
        'dl-4': makeItem('dl-4', 'file4.bin'),
      },
      downloadIds: ['dl-1', 'dl-2', 'dl-3', 'dl-4'],
      selectedIds: ['dl-1', 'dl-2', 'dl-3'],
      activeFilter: { type: 'all' },
    });
  });

  it('multi-selecting 3 rows and right-clicking one of them preserves selection and moves all 3 to queue; right-clicking unselected row targets only that row', async () => {
    vi.spyOn(useFluxaStore.getState(), 'moveDownloadToQueue').mockResolvedValue();
    vi.spyOn(coreClient, 'dispatch').mockResolvedValue({ ok: true } as any);

    const item2 = useFluxaStore.getState().downloads['dl-2']!;
    const item4 = useFluxaStore.getState().downloads['dl-4']!;

    // 1. Right click on dl-2 (already in selectedIds: dl-1, dl-2, dl-3) in DownloadRow
    const onSelect = vi.fn();
    const { rerender } = render(
      <DownloadRow
        item={item2}
        selected={true}
        compact={false}
        onSelect={onSelect}
        onOpenDrawer={vi.fn()}
        onPause={vi.fn()}
        onResume={vi.fn()}
        onRetry={vi.fn()}
        onDelete={vi.fn()}
      />
    );

    const row2 = screen.getByTestId('download-row-dl-2');
    fireEvent.contextMenu(row2);

    // Assert selectedIds is PRESERVED as ['dl-1', 'dl-2', 'dl-3']
    expect(useFluxaStore.getState().selectedIds).toEqual(['dl-1', 'dl-2', 'dl-3']);

    // Assert context menu shows multi-item action label
    expect(screen.getByText('Move 3 items to Queue')).toBeInTheDocument();

    // Hover or trigger queue submenu
    const moveTrigger = screen.getByText('Move 3 items to Queue').closest('button')!;
    fireEvent.mouseEnter(moveTrigger.parentElement!);

    const nightQueueBtn = await screen.findByRole('button', { name: /Night Queue/i });
    await act(async () => {
      fireEvent.click(nightQueueBtn);
    });

    // Assert moveDownloadToQueue was called for ALL 3 selected IDs
    expect(useFluxaStore.getState().moveDownloadToQueue).toHaveBeenCalledWith('dl-1', 'night');
    expect(useFluxaStore.getState().moveDownloadToQueue).toHaveBeenCalledWith('dl-2', 'night');
    expect(useFluxaStore.getState().moveDownloadToQueue).toHaveBeenCalledWith('dl-3', 'night');
    expect(useFluxaStore.getState().moveDownloadToQueue).not.toHaveBeenCalledWith('dl-4', 'night');

    // 2. Right click on dl-4 (NOT in selectedIds)
    rerender(
      <DownloadRow
        item={item4}
        selected={false}
        compact={false}
        onSelect={onSelect}
        onOpenDrawer={vi.fn()}
        onPause={vi.fn()}
        onResume={vi.fn()}
        onRetry={vi.fn()}
        onDelete={vi.fn()}
      />
    );

    const row4 = screen.getByTestId('download-row-dl-4');
    fireEvent.contextMenu(row4);

    // Assert selectedIds is now ONLY ['dl-4']
    expect(useFluxaStore.getState().selectedIds).toEqual(['dl-4']);

    // Assert context menu shows single-item label
    expect(screen.getByText('Move to Queue')).toBeInTheDocument();
  });

  it('hovering Move to Queue opens submenu and moving pointer from trigger -> leave -> submenu within grace window keeps submenu open without clicking', async () => {
    vi.useFakeTimers();

    useFluxaStore.setState({ selectedIds: ['dl-1'] });
    const item1 = useFluxaStore.getState().downloads['dl-1']!;
    render(
      <DownloadRow
        item={item1}
        selected={false}
        compact={false}
        onSelect={vi.fn()}
        onOpenDrawer={vi.fn()}
        onPause={vi.fn()}
        onResume={vi.fn()}
        onRetry={vi.fn()}
        onDelete={vi.fn()}
      />
    );

    // Open context menu
    const row = screen.getByTestId('download-row-dl-1');
    fireEvent.contextMenu(row);

    // 1. Hover Move to Queue trigger
    const moveTrigger = screen.getByText('Move to Queue').closest('div[class*="relative"]')!;
    fireEvent.mouseEnter(moveTrigger);

    // Submenu is open
    expect(screen.getByRole('button', { name: /Night Queue/i })).toBeInTheDocument();

    // 2. Mouse leaves the trigger toward submenu
    fireEvent.mouseLeave(moveTrigger);

    // Within grace window (e.g. 50ms), submenu must STILL be open
    act(() => {
      vi.advanceTimersByTime(50);
    });
    expect(screen.getByRole('button', { name: /Night Queue/i })).toBeInTheDocument();

    // 3. Pointer enters submenu within grace window
    const submenu = screen.getByTestId('queue-submenu');
    fireEvent.mouseEnter(submenu);

    // Advance beyond initial grace window (e.g. 250ms)
    act(() => {
      vi.advanceTimersByTime(250);
    });

    // Submenu must still be open
    expect(screen.getByRole('button', { name: /Night Queue/i })).toBeInTheDocument();

    // 4. Mouse leaves submenu
    fireEvent.mouseLeave(submenu);

    // After grace window (200ms), submenu closes
    act(() => {
      vi.advanceTimersByTime(200);
    });
    expect(screen.queryByRole('button', { name: /Night Queue/i })).not.toBeInTheDocument();

    vi.useRealTimers();
  });
});
