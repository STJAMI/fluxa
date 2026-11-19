import { describe, it, expect, beforeEach } from 'vitest';
import { useFluxaStore } from '../store/useFluxaStore';
import { CoreClient, setCoreClient } from '../lib/coreClient';
import { CoreEvent, DownloadItem, InitialStateSnapshot, ProgressBatchPayload } from '../lib/types.gen';

class TestClient implements CoreClient {
  readonly isMock = true;
  private subscribers = new Set<(event: CoreEvent) => void>();

  emit(event: CoreEvent) {
    for (const sub of this.subscribers) {
      sub(event);
    }
  }

  subscribe(fn: (event: CoreEvent) => void): () => void {
    this.subscribers.add(fn);
    return () => this.subscribers.delete(fn);
  }

  dispatch: CoreClient['dispatch'] = async (..._args: any[]): Promise<any> => {
    const snap: InitialStateSnapshot = {
      downloads: [],
      categories: [],
      queues: [],
      schedules: [],
      site_rules: [],
      stats_daily: [],
      settings: {
        default_download_dir: 'C:\\Downloads',
        default_connections: 8,
        max_global_connections: 32,
        global_speed_limit_bps: null,
        speed_limiter_enabled: false,
        theme: 'dark',
        compact_density: false,
        reduce_motion: false,
        close_to_tray: true,
        start_minimized: false,
        clipboard_monitor: true,
        show_mini_widget: false,
        prevent_sleep_while_downloading: true,
        write_mark_of_the_web: true,
        antivirus_enabled: false,
        antivirus_command: '',
        sound_on_complete: false,
        toast_on_complete: false,
        weekly_update_check: false,
        conflict_policy: 'rename',
        proxy: { kind: 'system' },
        language: 'en',
        onboarding_completed: true,
        max_network_retries: 5,
      },
      sniffed_media: [],
      portable_mode: false,
      data_dir: 'C:\\Data',
    };
    return snap as any;
  };

  async revealInFolder(_path: string): Promise<void> {}
  async openFile(_path: string): Promise<void> {}
  async pickDirectory(): Promise<string | null> {
    return null;
  }
}

function makeItem(id: string, revision = 1): DownloadItem {
  return {
    id,
    url: `https://example.com/${id}.bin`,
    final_url: `https://example.com/${id}.bin`,
    mirrors: [],
    file_name: `${id}.bin`,
    dir: 'C:\\Downloads',
    size: 10_000_000,
    downloaded: 0,
    status: 'downloading',
    kind: 'https',
    mode: 'segmented',
    category_id: 'cat-compressed',
    queue_id: null,
    max_connections: 4,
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
    revision,
  };
}

describe('progress_batch coalescing and activeCount last-write-wins', () => {
  let testClient: TestClient;

  beforeEach(async () => {
    testClient = new TestClient();
    setCoreClient(testClient);
    useFluxaStore.setState({ initialized: false });
    await useFluxaStore.getState().init();

    const dl1 = makeItem('dl-1', 1);
    const dl2 = makeItem('dl-2', 1);
    const dl3 = makeItem('dl-3', 1);

    useFluxaStore.setState({
      downloads: { 'dl-1': dl1, 'dl-2': dl2, 'dl-3': dl3 },
      downloadIds: ['dl-1', 'dl-2', 'dl-3'],
      activeCount: 3,
      globalSpeedBps: 3_000_000,
    });
  });

  it('adopts last-write-wins activeCount while preserving coalesced diffs across batches in same rAF frame', async () => {
    // Two progress_batch events dispatched before one rAF flush:
    // Batch 1: active_count 25, diffs for dl-1 and dl-2
    const batch1: ProgressBatchPayload = {
      timestamp_ms: Date.now(),
      global_speed_bps: 25_000_000,
      active_count: 25,
      diffs: [
        {
          id: 'dl-1',
          revision: 2,
          downloaded: 100_000,
          size: 10_000_000,
          speed_bps: 1_000_000,
          eta_secs: 10,
          status: 'downloading',
          error: null,
          segments: [],
        },
        {
          id: 'dl-2',
          revision: 2,
          downloaded: 200_000,
          size: 10_000_000,
          speed_bps: 1_000_000,
          eta_secs: 10,
          status: 'downloading',
          error: null,
          segments: [],
        },
      ],
    };

    // Batch 2: active_count 1, diff for dl-2 only
    const batch2: ProgressBatchPayload = {
      timestamp_ms: Date.now() + 1,
      global_speed_bps: 1_000_000,
      active_count: 1,
      diffs: [
        {
          id: 'dl-2',
          revision: 3,
          downloaded: 500_000,
          size: 10_000_000,
          speed_bps: 1_000_000,
          eta_secs: 9,
          status: 'downloading',
          error: null,
          segments: [],
        },
      ],
    };

    testClient.emit({ event: 'progress_batch', payload: batch1 });
    testClient.emit({ event: 'progress_batch', payload: batch2 });

    // Wait for rAF flush
    await new Promise((resolve) => requestAnimationFrame(resolve));
    await new Promise((resolve) => setTimeout(resolve, 30));

    const state = useFluxaStore.getState();

    // Assert: activeCount is 1 (last-write-wins)
    expect(state.activeCount).toBe(1);

    // Assert: dl-1's diff from batch 1 is still applied
    expect(state.downloads['dl-1'].downloaded).toBe(100_000);
    expect(state.downloads['dl-1'].revision).toBe(2);

    // Assert: dl-2 reflects batch 2
    expect(state.downloads['dl-2'].downloaded).toBe(500_000);
    expect(state.downloads['dl-2'].revision).toBe(3);
  });

  it('ignores diff for an id removed via download_removed between two batches', async () => {
    const batch1: ProgressBatchPayload = {
      timestamp_ms: Date.now(),
      global_speed_bps: 20_000_000,
      active_count: 2,
      diffs: [
        {
          id: 'dl-1',
          revision: 2,
          downloaded: 150_000,
          size: 10_000_000,
          speed_bps: 1_000_000,
          eta_secs: 10,
          status: 'downloading',
          error: null,
          segments: [],
        },
        {
          id: 'dl-2',
          revision: 2,
          downloaded: 250_000,
          size: 10_000_000,
          speed_bps: 1_000_000,
          eta_secs: 10,
          status: 'downloading',
          error: null,
          segments: [],
        },
      ],
    };

    // Emit batch 1
    testClient.emit({ event: 'progress_batch', payload: batch1 });

    // Emit download_removed for dl-2 between the two batches
    testClient.emit({ event: 'download_removed', payload: { id: 'dl-2' } });

    // Emit batch 2 with diff for dl-1 and dl-2
    const batch2: ProgressBatchPayload = {
      timestamp_ms: Date.now() + 2,
      global_speed_bps: 10_000_000,
      active_count: 1,
      diffs: [
        {
          id: 'dl-1',
          revision: 3,
          downloaded: 300_000,
          size: 10_000_000,
          speed_bps: 1_000_000,
          eta_secs: 9,
          status: 'downloading',
          error: null,
          segments: [],
        },
        {
          id: 'dl-2',
          revision: 3,
          downloaded: 999_999,
          size: 10_000_000,
          speed_bps: 1_000_000,
          eta_secs: 1,
          status: 'downloading',
          error: null,
          segments: [],
        },
      ],
    };
    testClient.emit({ event: 'progress_batch', payload: batch2 });

    // Wait for rAF flush
    await new Promise((resolve) => requestAnimationFrame(resolve));
    await new Promise((resolve) => setTimeout(resolve, 30));

    const state = useFluxaStore.getState();

    // dl-1 is updated to revision 3
    expect(state.downloads['dl-1'].downloaded).toBe(300_000);
    expect(state.downloads['dl-1'].revision).toBe(3);

    // dl-2 was removed and must not be resurrected by trailing batch diff
    expect(state.downloads['dl-2']).toBeUndefined();
    expect(state.downloadIds).not.toContain('dl-2');
  });
});
