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

describe('Store flush profiling and instrumentation', () => {
  let testClient: TestClient;

  beforeEach(async () => {
    testClient = new TestClient();
    setCoreClient(testClient);
    useFluxaStore.setState({ initialized: false });
    await useFluxaStore.getState().init();
  });

  it('invokes store.setState and creates performance.measure entries when progress diffs are flushed', async () => {
    const item: DownloadItem = {
      id: 'dl-inst-1',
      url: 'https://example.com/file.zip',
      final_url: 'https://example.com/file.zip',
      mirrors: [],
      file_name: 'file.zip',
      dir: 'C:\\Downloads',
      size: 100_000_000,
      downloaded: 10_000_000,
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
      revision: 1,
    };

    useFluxaStore.setState({
      downloads: { 'dl-inst-1': item },
      downloadIds: ['dl-inst-1'],
    });

    // Instrument store.setState exactly as benchmark.spec.ts does
    let storeFlushCalls = 0;
    const origSetState = useFluxaStore.setState;
    useFluxaStore.setState = (...args: any[]) => {
      storeFlushCalls++;
      return (origSetState as any).apply(useFluxaStore, args);
    };

    // Emit progress batch via handleCoreEvent / testClient
    const payload: ProgressBatchPayload = {
      timestamp_ms: Date.now(),
      global_speed_bps: 2_000_000,
      active_count: 1,
      diffs: [
        {
          id: 'dl-inst-1',
          revision: 2,
          downloaded: 12_000_000,
          size: 100_000_000,
          speed_bps: 2_000_000,
          eta_secs: 44,
          status: 'downloading',
          error: null,
          segments: [],
        },
      ],
    };

    testClient.emit({
      event: 'progress_batch',
      payload,
    });

    // Wait for rAF to execute flushPendingDiffs
    await new Promise((resolve) => requestAnimationFrame(resolve));
    await new Promise((resolve) => setTimeout(resolve, 50));

    expect(storeFlushCalls).toBeGreaterThan(0);
    expect(useFluxaStore.getState().downloads['dl-inst-1'].downloaded).toBe(12_000_000);

    // Verify Performance API measure entry
    if (typeof performance !== 'undefined' && performance.getEntriesByName) {
      const entries = performance.getEntriesByName('fluxa:store-flush');
      expect(entries.length).toBeGreaterThan(0);
    }

    useFluxaStore.setState = origSetState;
  });
});
