import { describe, it, expect, beforeEach, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
import { useFluxaStore } from '../store/useFluxaStore';
import { QueueHeader } from '../components/queues/QueueHeader';
import { coreClient } from '../lib/coreClient';

describe('Queues UI & Store Management', () => {
  beforeEach(() => {
    useFluxaStore.setState({
      queues: [
        { id: 'main', name: 'Main Queue', max_parallel: 4, schedule_id: null, speed_limit_bps: null },
        { id: 'night', name: 'Night Queue', max_parallel: 2, schedule_id: 's-1', speed_limit_bps: null },
      ],
      downloads: {
        'dl-1': {
          id: 'dl-1',
          url: 'https://example.com/file1.bin',
          final_url: null,
          mirrors: [],
          file_name: 'file1.bin',
          dir: 'C:\\Downloads',
          size: 1000,
          downloaded: 500,
          status: 'downloading',
          kind: 'https',
          mode: 'segmented',
          category_id: 'programs',
          queue_id: 'main',
          max_connections: 8,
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
        },
        'dl-2': {
          id: 'dl-2',
          url: 'https://example.com/file2.bin',
          final_url: null,
          mirrors: [],
          file_name: 'file2.bin',
          dir: 'C:\\Downloads',
          size: 2000,
          downloaded: 0,
          status: 'queued',
          kind: 'https',
          mode: 'segmented',
          category_id: 'programs',
          queue_id: 'night',
          max_connections: 8,
          speed_limit_bps: null,
          speed_bps: 0,
          eta_secs: null,
          created_at: 200,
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
        },
      },
      downloadIds: ['dl-1', 'dl-2'],
      activeFilter: { type: 'all' },
    });
  });

  it('creates, renames, and updates max_parallel on queues', async () => {
    const dispatchSpy = vi.spyOn(coreClient, 'dispatch');

    // 1. Create queue
    const created = await useFluxaStore.getState().createQueue('Work Queue', 6);
    expect(created.name).toBe('Work Queue');
    expect(created.max_parallel).toBe(6);
    expect(dispatchSpy).toHaveBeenCalledWith('upsert_queue', expect.objectContaining({ name: 'Work Queue' }));

    // 2. Rename queue
    await useFluxaStore.getState().renameQueue(created.id, 'Work Downloads');
    expect(dispatchSpy).toHaveBeenCalledWith('upsert_queue', expect.objectContaining({ name: 'Work Downloads' }));

    // 3. Update parallel limit (clamped 1-16)
    await useFluxaStore.getState().updateQueueMaxParallel(created.id, 12);
    expect(dispatchSpy).toHaveBeenCalledWith('upsert_queue', expect.objectContaining({ max_parallel: 12 }));

    dispatchSpy.mockRestore();
  });

  it('prevents deleting Main Queue and moves downloads to Main Queue on deleting other queues', async () => {
    const dispatchSpy = vi.spyOn(coreClient, 'dispatch');

    // Attempt deleting Main Queue -> ignored
    await useFluxaStore.getState().deleteQueue('main');
    expect(useFluxaStore.getState().queues.some((q) => q.id === 'main')).toBe(true);

    // Delete Night Queue -> dl-2 must be moved to 'main'
    await useFluxaStore.getState().deleteQueue('night');
    expect(dispatchSpy).toHaveBeenCalledWith('delete_queue', { id: 'night' });
    expect(useFluxaStore.getState().downloads['dl-2'].queue_id).toBe('main');

    dispatchSpy.mockRestore();
  });

  it('moves downloads between queues and reorders queue items', async () => {
    const dispatchSpy = vi.spyOn(coreClient, 'dispatch');

    // Move dl-1 from 'main' to 'night'
    await useFluxaStore.getState().moveDownloadToQueue('dl-1', 'night');
    expect(dispatchSpy).toHaveBeenCalledWith('move_download_to_queue', { id: 'dl-1', queue_id: 'night' });
    expect(useFluxaStore.getState().downloads['dl-1'].queue_id).toBe('night');

    // Reorder queue
    await useFluxaStore.getState().reorderQueue('night', ['dl-2', 'dl-1']);
    expect(dispatchSpy).toHaveBeenCalledWith('reorder_queue', {
      queue_id: 'night',
      ordered_download_ids: ['dl-2', 'dl-1'],
    });

    dispatchSpy.mockRestore();
  });

  it('QueueHeader renders queue status, stats, controls, and disables delete for main queue', () => {
    // Main Queue (has dl-1 which is downloading -> state is Running)
    const { unmount } = render(<QueueHeader queueId="main" />);
    expect(screen.getByText('Main Queue')).toBeDefined();
    expect(screen.getByTestId('queue-state-badge').textContent).toContain('Running');
    expect(screen.getByText('1 active')).toBeDefined();

    const deleteBtn = screen.getByTestId('delete-queue-btn') as HTMLButtonElement;
    expect(deleteBtn.disabled).toBe(true);

    unmount();

    // Night Queue (has dl-2 which is queued -> state is Stopped)
    render(<QueueHeader queueId="night" />);
    expect(screen.getByText('Night Queue')).toBeDefined();
    expect(screen.getByTestId('queue-state-badge').textContent).toContain('Stopped');
    expect(screen.getByText('1 queued')).toBeDefined();

    const deleteBtnNight = screen.getByTestId('delete-queue-btn') as HTMLButtonElement;
    expect(deleteBtnNight.disabled).toBe(false);
  });
});
