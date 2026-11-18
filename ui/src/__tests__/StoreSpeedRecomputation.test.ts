import { describe, it, expect, beforeEach } from 'vitest';
import { useFluxaStore } from '../store/useFluxaStore';
import { CoreClient, setCoreClient } from '../lib/coreClient';
import { CoreEvent, DownloadItem, InitialStateSnapshot } from '../lib/types.gen';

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
  }

  async revealInFolder(_path: string): Promise<void> {}
  async openFile(_path: string): Promise<void> {}
  async pickDirectory(): Promise<string | null> {
    return null;
  }
}

function makeItem(id: string, status: DownloadItem['status'], speedBps: number): DownloadItem {
  return {
    id,
    url: `https://example.com/${id}.bin`,
    final_url: `https://example.com/${id}.bin`,
    mirrors: [],
    file_name: `${id}.bin`,
    dir: 'C:\\Downloads',
    size: 10_000_000,
    downloaded: 1_000_000,
    status,
    kind: 'https',
    mode: 'segmented',
    category_id: 'cat-compressed',
    queue_id: null,
    max_connections: 8,
    speed_limit_bps: null,
    speed_bps: speedBps,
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

describe('Store speed and activeCount recomputation', () => {
  let testClient: TestClient;

  beforeEach(async () => {
    testClient = new TestClient();
    setCoreClient(testClient);
    useFluxaStore.setState({ initialized: false });
    await useFluxaStore.getState().init();

    // Reset store state with 2 downloading items and active globalSpeedBps
    const item1 = makeItem('dl-1', 'downloading', 2_000_000);
    const item2 = makeItem('dl-2', 'downloading', 3_000_000);
    useFluxaStore.setState({
      downloads: { 'dl-1': item1, 'dl-2': item2 },
      downloadIds: ['dl-1', 'dl-2'],
      globalSpeedBps: 5_000_000,
      activeCount: 2,
    });
  });

  it('recomputes globalSpeedBps and activeCount to 0 when download_upserted moves every item out of downloading', () => {
    expect(useFluxaStore.getState().globalSpeedBps).toBe(5_000_000);
    expect(useFluxaStore.getState().activeCount).toBe(2);

    // Upsert dl-1 to paused with 0 speed
    testClient.emit({
      event: 'download_upserted',
      payload: makeItem('dl-1', 'paused', 0),
    } as CoreEvent);

    // Upsert dl-2 to paused with 0 speed (no progress_batch is emitted)
    testClient.emit({
      event: 'download_upserted',
      payload: makeItem('dl-2', 'paused', 0),
    } as CoreEvent);

    // Assert that the store has recomputed globalSpeedBps and activeCount to 0
    expect(useFluxaStore.getState().activeCount).toBe(0);
    expect(useFluxaStore.getState().globalSpeedBps).toBe(0);
  });

  it('recomputes globalSpeedBps and activeCount to 0 when download_removed removes the last downloading item', () => {
    const item3 = makeItem('dl-3', 'downloading', 4_000_000);
    useFluxaStore.setState({
      downloads: { 'dl-3': item3 },
      downloadIds: ['dl-3'],
      globalSpeedBps: 4_000_000,
      activeCount: 1,
    });

    // Remove dl-3 without any further progress_batch
    testClient.emit({
      event: 'download_removed',
      payload: { id: 'dl-3' },
    } as CoreEvent);

    expect(useFluxaStore.getState().activeCount).toBe(0);
    expect(useFluxaStore.getState().globalSpeedBps).toBe(0);
  });
});
