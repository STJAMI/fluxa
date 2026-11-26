import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { render, screen } from '@testing-library/react';
import { TauriCoreClient, setCoreClient } from '../lib/coreClient';
import { MockCoreClient } from '../lib/mockCoreClient';
import { useFluxaStore } from '../store/useFluxaStore';
import { StatusBar } from '../components/layout/StatusBar';
import { DownloadItem } from '../lib/types.gen';

let tauriEventListener: ((event: { event: string; id: number; payload: unknown }) => void) | null = null;

vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn(async (eventName: string, handler: (event: any) => void) => {
    if (eventName === 'fluxa://core-event') {
      tauriEventListener = handler;
    }
    return () => {};
  }),
}));

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async (cmd: string) => {
    if (cmd === 'fluxa_dispatch') {
      return {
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
          antivirus_enabled: true,
          antivirus_command: '',
          sound_on_complete: true,
          toast_on_complete: true,
          weekly_update_check: true,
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
    }
    return null;
  }),
}));

describe('TauriCoreClient Wire Event Listener and Store Integration', () => {
  beforeEach(() => {
    tauriEventListener = null;
    TauriCoreClient.hasWarnedMismatch = false;
    useFluxaStore.setState({
      downloads: {},
      downloadIds: [],
      activeCount: 0,
      globalSpeedBps: 0,
      initialized: false,
    });
  });

  afterEach(() => {
    setCoreClient(null);
    vi.restoreAllMocks();
  });

  it('correctly sets isMock flags on clients', () => {
    const tauri = new TauriCoreClient();
    const mock = new MockCoreClient();
    expect(tauri.isMock).toBe(false);
    expect(mock.isMock).toBe(true);
  });

  it('receives REAL wire shape events and updates store items, speed_bps and eta_secs', async () => {
    const client = new TauriCoreClient();
    setCoreClient(client);

    // Allow initEventListener dynamic import to resolve
    await new Promise((r) => setTimeout(r, 20));
    expect(tauriEventListener).toBeDefined();

    // Initialize the store so it subscribes to coreClient
    await useFluxaStore.getState().init();

    const realDownloadItem: DownloadItem = {
      id: 'dl-real-wire-test',
      url: 'https://example.com/test-distro.iso',
      final_url: 'https://example.com/test-distro.iso',
      mirrors: [],
      file_name: 'test-distro.iso',
      dir: 'C:\\Downloads',
      size: 50_000_000,
      downloaded: 0,
      status: 'downloading',
      kind: 'https',
      mode: 'segmented',
      category_id: 'cat-compressed',
      queue_id: null,
      max_connections: 8,
      speed_limit_bps: null,
      speed_bps: 2_000_000,
      error: null,
      created_at: Date.now(),
      headers: {},
      segments: [],
      post_action: { type: 'none' },
      tags: [],
      rating: 0,
      notes: '',
    };

    // 1. Real Tauri wire shape emitted by Rust for download_upserted
    // CoreEvent serialized with #[serde(tag = "event", content = "payload", rename_all = "snake_case")]
    // Emitted via tauri::Emitter::emit("fluxa://core-event", &ev)
    const wireUpsertedEvent = {
      event: 'fluxa://core-event',
      id: 1,
      payload: {
        event: 'download_upserted',
        payload: realDownloadItem,
      },
    };

    // Fire the event through Tauri event listener
    tauriEventListener!(wireUpsertedEvent);

    // Verify the store received and saved the item
    const storedItem = useFluxaStore.getState().downloads['dl-real-wire-test'];
    expect(storedItem).toBeDefined();
    expect(storedItem?.file_name).toBe('test-distro.iso');
    expect(storedItem?.status).toBe('downloading');

    // 2. Real Tauri wire shape emitted by Rust for progress_batch
    const wireProgressEvent = {
      event: 'fluxa://core-event',
      id: 2,
      payload: {
        event: 'progress_batch',
        payload: {
          timestamp_ms: Date.now(),
          global_speed_bps: 10_500_000,
          active_count: 1,
          diffs: [
            {
              id: 'dl-real-wire-test',
              downloaded: 15_000_000,
              size: 50_000_000,
              speed_bps: 10_500_000,
              eta_secs: 4,
              status: 'downloading',
              error: null,
              segments: [],
            },
          ],
        },
      },
    };

    // Fire the progress event through Tauri event listener
    tauriEventListener!(wireProgressEvent);

    // Wait for rAF batch flush in store
    await new Promise((r) => setTimeout(r, 50));

    // Assert that the store got the live speed_bps and eta_secs
    const updatedItem = useFluxaStore.getState().downloads['dl-real-wire-test'];
    expect(updatedItem).toBeDefined();
    expect(updatedItem.downloaded).toBe(15_000_000);
    expect(updatedItem.speed_bps).toBe(10_500_000);
    expect(updatedItem.eta_secs).toBe(4);
    expect(useFluxaStore.getState().globalSpeedBps).toBe(10_500_000);
  });

  it('triggers runtime shape guard warning on malformed wire payload', async () => {
    const warnSpy = vi.spyOn(console, 'warn').mockImplementation(() => {});
    new TauriCoreClient();
    await new Promise((r) => setTimeout(r, 20));

    // Malformed wire event (not matching { event: string, payload: any })
    const badWireEvent = {
      event: 'fluxa://core-event',
      id: 99,
      payload: 'invalid-string-payload',
    };

    tauriEventListener!(badWireEvent);

    expect(warnSpy).toHaveBeenCalledWith(
      '[TauriCoreClient] Received unexpected wire event shape:',
      'invalid-string-payload'
    );
  });

  it('renders "Mock core" badge in StatusBar when MockCoreClient is active, hides it for Tauri', () => {
    setCoreClient(new MockCoreClient());
    const { unmount } = render(<StatusBar />);
    expect(screen.getByTestId('mock-core-badge')).toBeInTheDocument();
    expect(screen.getByTestId('mock-core-badge').textContent).toBe('Mock core');
    unmount();

    setCoreClient(new TauriCoreClient());
    render(<StatusBar />);
    expect(screen.queryByTestId('mock-core-badge')).not.toBeInTheDocument();
  });

  it('allows queued item to legitimately transition to downloading via a diff with newer revision and rejects stale diffs', async () => {
    const client = new TauriCoreClient();
    setCoreClient(client);
    await new Promise((r) => setTimeout(r, 20));
    await useFluxaStore.getState().init();

    // 1. Initial queued item with revision 10
    const queuedItem: DownloadItem = {
      id: 'dl-queued-transition',
      url: 'https://example.com/file.tar',
      final_url: 'https://example.com/file.tar',
      mirrors: [],
      file_name: 'file.tar',
      dir: 'C:\\Downloads',
      size: 10_000_000,
      downloaded: 0,
      status: 'queued',
      kind: 'https',
      mode: 'segmented',
      category_id: 'cat-compressed',
      queue_id: 'queue-main',
      max_connections: 4,
      speed_limit_bps: null,
      speed_bps: 0,
      error: null,
      created_at: Date.now(),
      headers: {},
      segments: [],
      post_action: { type: 'none' },
      tags: [],
      rating: 0,
      notes: '',
      revision: 10,
    };

    tauriEventListener!({
      event: 'fluxa://core-event',
      id: 101,
      payload: {
        event: 'download_upserted',
        payload: queuedItem,
      },
    });

    expect(useFluxaStore.getState().downloads['dl-queued-transition'].status).toBe('queued');
    expect(useFluxaStore.getState().downloads['dl-queued-transition'].revision).toBe(10);

    // 2. Engine begins downloading the item, emitting diff with newer revision 11
    tauriEventListener!({
      event: 'fluxa://core-event',
      id: 102,
      payload: {
        event: 'progress_batch',
        payload: {
          timestamp_ms: Date.now(),
          global_speed_bps: 5_000_000,
          active_count: 1,
          diffs: [
            {
              id: 'dl-queued-transition',
              revision: 11,
              downloaded: 100_000,
              size: 10_000_000,
              speed_bps: 5_000_000,
              eta_secs: 2,
              status: 'downloading',
              error: null,
              segments: [],
            },
          ],
        },
      },
    });

    await new Promise((r) => setTimeout(r, 50));

    // Under revision ordering (replacing the old guard), queued item legitimately starts!
    const activeItem = useFluxaStore.getState().downloads['dl-queued-transition'];
    expect(activeItem.status).toBe('downloading');
    expect(activeItem.downloaded).toBe(100_000);
    expect(activeItem.revision).toBe(11);

    // 3. A stale diff from revision 10 (or older) arrives
    tauriEventListener!({
      event: 'fluxa://core-event',
      id: 103,
      payload: {
        event: 'progress_batch',
        payload: {
          timestamp_ms: Date.now(),
          global_speed_bps: 0,
          active_count: 0,
          diffs: [
            {
              id: 'dl-queued-transition',
              revision: 10,
              downloaded: 0,
              size: 10_000_000,
              speed_bps: 0,
              eta_secs: null,
              status: 'queued',
              error: null,
              segments: [],
            },
          ],
        },
      },
    });

    await new Promise((r) => setTimeout(r, 50));

    // Stale diff was ignored; download remains at revision 11 downloading
    const keptItem = useFluxaStore.getState().downloads['dl-queued-transition'];
    expect(keptItem.status).toBe('downloading');
    expect(keptItem.downloaded).toBe(100_000);
    expect(keptItem.revision).toBe(11);
  });
});
