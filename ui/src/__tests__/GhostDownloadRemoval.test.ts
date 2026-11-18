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

function makeItem(id: string): DownloadItem {
  return {
    id,
    url: `http://localhost/${id}.bin`,
    final_url: `http://localhost/${id}.bin`,
    file_name: `${id}.bin`,
    dir: 'C:\\Downloads',
    size: 10_000_000,
    downloaded: 1_000_000,
    status: 'downloading',
    mode: 'segmented',
    kind: 'https',
    max_connections: 4,
    speed_bps: 1_000_000,
    eta_secs: 9,
    created_at: 1000,
    completed_at: null,
    error: null,
    checksum_algo: undefined,
    expected_checksum: undefined,
    computed_checksum: undefined,
    category_id: 'cat-compressed',
    queue_id: null,
    headers: {},
    etag: null,
    last_modified: null,
    speed_limit_bps: null,
    post_action: { type: 'none' },
    tags: [],
    rating: 0,
    notes: '',
    page_url: null,
    revision: 1,
    mirrors: [],
    segments: [],
  };
}

describe('Ghost Download Removal Invariant', () => {
  let client: TestClient;

  beforeEach(async () => {
    client = new TestClient();
    setCoreClient(client);
    await useFluxaStore.getState().init();
  });

  it('does NOT resurrect a removed download when trailing download_upserted or progress_batch arrives after removal', async () => {
    // 1. Add 25 downloads
    const items: DownloadItem[] = [];
    for (let i = 1; i <= 25; i++) {
      const item = makeItem(`dl-${i}`);
      items.push(item);
      client.emit({ event: 'download_upserted', payload: item });
    }

    const stateAfterAdd = useFluxaStore.getState();
    expect(stateAfterAdd.downloadIds.length).toBe(25);
    expect(stateAfterAdd.sidebarCounts.all).toBe(25);

    // 2. Remove 24 downloads (dl-1 through dl-24), keeping only dl-25
    for (let i = 1; i <= 24; i++) {
      client.emit({ event: 'download_removed', payload: { id: `dl-${i}` } });
    }

    const stateAfterRemove = useFluxaStore.getState();
    expect(stateAfterRemove.downloadIds.length).toBe(1);
    expect(stateAfterRemove.downloadIds).toEqual(['dl-25']);
    expect(stateAfterRemove.sidebarCounts.all).toBe(1);

    // 3. Trailing in-flight worker event: download_upserted arrives for dl-1 after it was removed
    client.emit({
      event: 'download_upserted',
      payload: {
        ...items[0],
        downloaded: 2_000_000,
        revision: 2,
      },
    });

    // 4. Trailing progress batch arrives containing dl-2 (which was removed)
    const trailingBatch: ProgressBatchPayload = {
      timestamp_ms: Date.now(),
      global_speed_bps: 1_000_000,
      active_count: 1,
      diffs: [
        {
          id: 'dl-2',
          revision: 2,
          downloaded: 2_500_000,
          size: 10_000_000,
          speed_bps: 1_000_000,
          eta_secs: 7,
          status: 'downloading',
          error: null,
          segments: [],
        },
      ],
    };
    client.emit({ event: 'progress_batch', payload: trailingBatch });

    // Wait for any rAF
    await new Promise((r) => setTimeout(r, 50));

    // 5. Invariant: only 1 download should exist (dl-25); dl-1 and dl-2 must NOT be resurrected!
    const finalState = useFluxaStore.getState();
    expect(finalState.downloadIds).toEqual(['dl-25']);
    expect(finalState.downloadIds.length).toBe(1);
    expect(finalState.downloads['dl-1']).toBeUndefined();
    expect(finalState.downloads['dl-2']).toBeUndefined();
    expect(finalState.sidebarCounts.all).toBe(1);
  });
});
