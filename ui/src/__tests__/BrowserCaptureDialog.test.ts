// @ts-nocheck
import { describe, it, expect, beforeEach } from 'vitest';
import { useFluxaStore } from '../store/useFluxaStore';
import { CoreClient, setCoreClient } from '../lib/coreClient';
import { CoreEvent, AddDownloadRequest, InitialStateSnapshot } from '../lib/types.gen';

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

describe('BrowserCaptureRequested Event and Dialog Prefill Store Unit Tests', () => {
  let client: TestClient;

  beforeEach(async () => {
    client = new TestClient();
    setCoreClient(client);
    useFluxaStore.setState({ initialized: false });
    await useFluxaStore.getState().init();
    useFluxaStore.setState({
      addDialogOpen: false,
      pendingCaptureRequest: null,
    });
  });

  it('handleCoreEvent handles browser_capture_requested by opening dialog and setting pendingCaptureRequest', () => {
    const store = useFluxaStore.getState();
    expect(store.addDialogOpen).toBe(false);
    expect(store.pendingCaptureRequest).toBeNull();

    const sampleRequest: AddDownloadRequest = {
      url: 'https://cdn.example.com/videos/stream.mp4',
      file_name: 'stream.mp4',
      referer: 'https://example.com/watch?v=42',
      cookies: 'session_token=xyz987',
      user_agent: 'Mozilla/5.0 TestBrowser',
      start_mode: 'start_now',
    };

    const event: CoreEvent = {
      event: 'browser_capture_requested',
      payload: sampleRequest,
    };

    // Trigger via client event emission
    client.emit(event);

    const updated = useFluxaStore.getState();
    expect(updated.addDialogOpen).toBe(true);
    expect(updated.pendingCaptureRequest).not.toBeNull();
    expect(updated.pendingCaptureRequest?.url).toBe('https://cdn.example.com/videos/stream.mp4');
    expect(updated.pendingCaptureRequest?.file_name).toBe('stream.mp4');
    expect(updated.pendingCaptureRequest?.cookies).toBe('session_token=xyz987');
  });

  it('openAddDialogWithRequest and clearPendingCaptureRequest manage pending state cleanly', () => {
    const sampleRequest: AddDownloadRequest = {
      url: 'https://example.com/archive.zip',
      file_name: 'archive.zip',
    };

    useFluxaStore.getState().openAddDialogWithRequest(sampleRequest);
    expect(useFluxaStore.getState().addDialogOpen).toBe(true);
    expect(useFluxaStore.getState().pendingCaptureRequest?.url).toBe('https://example.com/archive.zip');

    useFluxaStore.getState().clearPendingCaptureRequest();
    expect(useFluxaStore.getState().pendingCaptureRequest).toBeNull();
    // addDialogOpen remains open
    expect(useFluxaStore.getState().addDialogOpen).toBe(true);
  });
});
