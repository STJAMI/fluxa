import {
  CoreCommandMap,
  CoreEvent,
  DownloadId,
  DownloadItem,
  InitialStateSnapshot,
  ProbeResult,
  ProgressBatchPayload,
  ProgressDiff,
  AppSettings,
  Category,
  QueueConfig,
  ScheduleConfig,
  DailyStats,
  SegmentView,
  PostDownloadAction,
} from './types.gen';
import { APP_NAME } from './brand.gen';

export type DispatchArgs<K extends keyof CoreCommandMap> =
  CoreCommandMap[K]['payload'] extends undefined | never
    ? [command: K]
    : [command: K, payload: CoreCommandMap[K]['payload']];

export interface CoreClient {
  readonly isMock?: boolean;
  dispatch<K extends keyof CoreCommandMap>(
    ...args: DispatchArgs<K>
  ): Promise<CoreCommandMap[K]['result']>;

  subscribe(handler: (event: CoreEvent) => void): () => void;
  revealInFolder(path: string, downloadId?: string): Promise<void>;
  openFile(path: string, downloadId?: string): Promise<void>;
  pickDirectory(): Promise<string | null>;
  getSnapshot?(): InitialStateSnapshot | undefined;
  simulateTick?(): void;
}

export function isTauriEnvironment(): boolean {
  if (typeof window === 'undefined') return false;
  return '__TAURI_INTERNALS__' in window || '__TAURI__' in window;
}

// ---------------------------------------------------------------------------
// Real Tauri Core Client implementation
// ---------------------------------------------------------------------------
export class TauriCoreClient implements CoreClient {
  readonly isMock = false;
  private subscribers = new Set<(event: CoreEvent) => void>();
  public static hasWarnedMismatch = false;

  constructor() {
    this.initEventListener();
  }

  private async initEventListener() {
    try {
      const { listen } = await import('@tauri-apps/api/event');
      await listen<unknown>('fluxa://core-event', (event) => {
        const raw = event.payload;
        // Runtime shape guard: wire payload must be an object with string "event" field
        if (
          typeof raw === 'object' &&
          raw !== null &&
          'event' in raw &&
          typeof (raw as { event: unknown }).event === 'string'
        ) {
          const coreEvent = raw as CoreEvent;
          for (const handler of this.subscribers) {
            handler(coreEvent);
          }
        } else {
          if (!TauriCoreClient.hasWarnedMismatch) {
            TauriCoreClient.hasWarnedMismatch = true;
            console.warn('[TauriCoreClient] Received unexpected wire event shape:', raw);
          }
        }
      });
    } catch (err) {
      console.warn('[TauriCoreClient] Failed to bind core event listener:', err);
    }
  }

  async dispatch<K extends keyof CoreCommandMap>(
    ...args: DispatchArgs<K>
  ): Promise<CoreCommandMap[K]['result']> {
    const { invoke } = await import('@tauri-apps/api/core');
    const command = args[0];
    const payload = args[1];
    const wireCommand = payload !== undefined ? { command, payload } : { command };
    return invoke('fluxa_dispatch', { command: wireCommand });
  }

  subscribe(handler: (event: CoreEvent) => void): () => void {
    this.subscribers.add(handler);
    return () => {
      this.subscribers.delete(handler);
    };
  }

  async revealInFolder(path: string, downloadId?: string): Promise<void> {
    try {
      await this.dispatch('open_folder', { path, download_id: downloadId });
    } catch (err) {
      console.error('[Tauri] revealInFolder failed:', err);
      const msg = err instanceof Error ? err.message : String(err);
      try {
        const { useFluxaStore } = await import('../store/useFluxaStore');
        useFluxaStore.getState().showErrorToast(msg, 'Open Folder Failed');
      } catch {}
      throw err;
    }
  }

  async openFile(path: string, downloadId?: string): Promise<void> {
    try {
      await this.dispatch('open_file', { path, download_id: downloadId });
    } catch (err) {
      console.error('[Tauri] openFile failed:', err);
      const msg = err instanceof Error ? err.message : String(err);
      try {
        const { useFluxaStore } = await import('../store/useFluxaStore');
        useFluxaStore.getState().showErrorToast(msg, 'Open File Failed');
      } catch {}
      throw err;
    }
  }

  async pickDirectory(): Promise<string | null> {
    try {
      const { invoke } = await import('@tauri-apps/api/core');
      const selected = await invoke<string | null>('plugin:dialog|open', {
        directory: true,
        multiple: false,
      });
      return typeof selected === 'string' ? selected : null;
    } catch {
      return null;
    }
  }
}

// ---------------------------------------------------------------------------
// Realistic Mock Core Client for Offline Browser Dev & Playwright E2E Tests
// ---------------------------------------------------------------------------
export class MockCoreClient implements CoreClient {
  readonly isMock = true;
  private subscribers = new Set<(event: CoreEvent) => void>();
  private snapshot: InitialStateSnapshot;
  private downloadRevisions = new Map<string, number>();

  constructor() {
    this.snapshot = this.createInitialSnapshot();
    this.startProgressSimulation();
  }

  private nextRevision(id: string, initialRev: number = 0): number {
    const current = this.downloadRevisions.get(id);
    const base = current !== undefined ? current : initialRev;
    const r = base + 1;
    this.downloadRevisions.set(id, r);
    return r;
  }

  private createInitialSnapshot(): InitialStateSnapshot {
    const defaultCategories: Category[] = [
      { id: 'cat-compressed', name: 'Compressed', extensions: ['zip', 'rar', '7z', 'tar', 'gz', 'xz', 'bz2'], default_dir: 'C:\\Users\\Mock\\Downloads\\Compressed', color: '#F59E0B', domain_rules: [] },
      { id: 'cat-documents', name: 'Documents', extensions: ['pdf', 'doc', 'docx', 'xls', 'xlsx', 'ppt', 'pptx', 'txt', 'epub'], default_dir: 'C:\\Users\\Mock\\Downloads\\Documents', color: '#3B82F6', domain_rules: [] },
      { id: 'cat-music', name: 'Music', extensions: ['mp3', 'flac', 'wav', 'aac', 'ogg', 'm4a', 'opus'], default_dir: 'C:\\Users\\Mock\\Downloads\\Music', color: '#EC4899', domain_rules: [] },
      { id: 'cat-video', name: 'Video', extensions: ['mp4', 'mkv', 'webm', 'avi', 'mov', 'flv', 'ts'], default_dir: 'C:\\Users\\Mock\\Downloads\\Video', color: '#8B5CF6', domain_rules: [] },
      { id: 'cat-programs', name: 'Programs', extensions: ['exe', 'msi', 'iso', 'dmg', 'apk', 'deb', 'rpm'], default_dir: 'C:\\Users\\Mock\\Downloads\\Programs', color: '#10B981', domain_rules: [] },
      { id: 'cat-torrents', name: 'Torrents', extensions: ['torrent'], default_dir: 'C:\\Users\\Mock\\Downloads\\Torrents', color: '#06B6D4', domain_rules: [] },
      { id: 'cat-other', name: 'Other', extensions: [], default_dir: 'C:\\Users\\Mock\\Downloads', color: '#6B7280', domain_rules: [] },
    ];

    const defaultQueues: QueueConfig[] = [
      { id: 'queue-main', name: 'Main Queue', max_parallel: 2, speed_limit_bps: null },
      { id: 'queue-night', name: 'Night Queue', max_parallel: 4, speed_limit_bps: 10_000_000 },
    ];

    const defaultSchedules: ScheduleConfig[] = [
      {
        id: 'sched-night',
        name: 'Overnight Download Window',
        start_time: '02:00',
        stop_time: '07:00',
        days_of_week: [1, 2, 3, 4, 5, 6, 7],
        repeat: true,
        action_on_finish: { type: 'sleep' },
        speed_limit_during_bps: null,
        enabled: false,
      },
    ];

    const defaultSettings: AppSettings = {
      default_download_dir: 'C:\\Users\\Mock\\Downloads',
      default_connections: 8,
      max_global_connections: 32,
      global_speed_limit_bps: null,
      speed_limiter_enabled: false,
      time_of_day_speed_rule: null,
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
      antivirus_command: 'MpCmdRun.exe -Scan -ScanType 3 -File',
      sound_on_complete: true,
      toast_on_complete: true,
      weekly_update_check: true,
      conflict_policy: 'rename',
      proxy: { kind: 'system' },
      language: 'en',
      onboarding_completed: true,
      torrent_seeding_ratio_limit: 1.5,
      torrent_seeding_minutes_limit: 60,
      max_network_retries: 5,
      default_queue_id: 'main',
      default_post_queue_action: { type: 'none' },
    };

    const mockDownloads: DownloadItem[] = [
      {
        id: 'dl-ubuntu-2404',
        url: 'https://releases.ubuntu.com/24.04/ubuntu-24.04-desktop-amd64.iso',
        final_url: 'https://releases.ubuntu.com/24.04/ubuntu-24.04-desktop-amd64.iso',
        mirrors: ['https://mirror.ox.ac.uk/ubuntu-releases/24.04/ubuntu-24.04-desktop-amd64.iso'],
        file_name: 'ubuntu-24.04-desktop-amd64.iso',
        dir: 'C:\\Users\\Mock\\Downloads\\Programs',
        size: 5_153_960_960,
        downloaded: 2_320_000_000,
        status: 'downloading',
        kind: 'https',
        mode: 'segmented',
        category_id: 'cat-programs',
        queue_id: 'queue-main',
        max_connections: 8,
        speed_limit_bps: null,
        speed_bps: 28_450_000,
        eta_secs: 100,
        created_at: Date.now() - 120_000,
        headers: { 'Accept': '*/*', 'User-Agent': `${APP_NAME}/1.0` },
        etag: '"193b2e-616da2ef3c880"',
        last_modified: 'Thu, 25 Apr 2024 14:00:00 GMT',
        checksum_algo: 'sha256',
        expected_checksum: '81ae68e9e4a81d0dfa0d2449fc10ee1eb270a4a8',
        segments: this.createMockSegments(5_153_960_960, 2_320_000_000, 8, 28_450_000),
        post_action: { type: 'none' },
        tags: ['iso', 'linux', 'ubuntu'],
        rating: 5,
        notes: 'Ubuntu 24.04 Noble Numbat Desktop Image',
      },
      {
        id: 'dl-blender-430',
        url: 'https://download.blender.org/release/Blender4.3/blender-4.3.0-windows-x64.msi',
        final_url: 'https://download.blender.org/release/Blender4.3/blender-4.3.0-windows-x64.msi',
        mirrors: [],
        file_name: 'blender-4.3.0-windows-x64.msi',
        dir: 'C:\\Users\\Mock\\Downloads\\Programs',
        size: 367_000_000,
        downloaded: 256_000_000,
        status: 'downloading',
        kind: 'https',
        mode: 'segmented',
        category_id: 'cat-programs',
        queue_id: 'queue-main',
        max_connections: 4,
        speed_limit_bps: null,
        speed_bps: 12_800_000,
        eta_secs: 9,
        created_at: Date.now() - 45_000,
        headers: {},
        etag: '"3b80-60a4f5d"',
        segments: this.createMockSegments(367_000_000, 256_000_000, 4, 12_800_000),
        post_action: { type: 'open_folder' },
        tags: ['3d', 'modeling'],
        rating: 4,
        notes: 'Blender 3D open-source creation suite',
      },
      {
        id: 'dl-nodejs-22',
        url: 'https://nodejs.org/dist/v22.11.0/node-v22.11.0-x64.msi',
        final_url: 'https://nodejs.org/dist/v22.11.0/node-v22.11.0-x64.msi',
        mirrors: [],
        file_name: 'node-v22.11.0-x64.msi',
        dir: 'C:\\Users\\Mock\\Downloads\\Programs',
        size: 32_800_000,
        downloaded: 0,
        status: 'queued',
        kind: 'https',
        mode: 'segmented',
        category_id: 'cat-programs',
        queue_id: 'queue-main',
        max_connections: 4,
        speed_limit_bps: null,
        speed_bps: 0,
        created_at: Date.now() - 30_000,
        headers: {},
        segments: [],
        post_action: { type: 'none' },
        tags: ['runtime', 'javascript'],
        rating: 0,
        notes: '',
      },
      {
        id: 'dl-linux-kernel',
        url: 'https://cdn.kernel.org/pub/linux/kernel/v6.x/linux-6.12.tar.xz',
        final_url: 'https://cdn.kernel.org/pub/linux/kernel/v6.x/linux-6.12.tar.xz',
        mirrors: [],
        file_name: 'linux-6.12.tar.xz',
        dir: 'C:\\Users\\Mock\\Downloads\\Compressed',
        size: 148_000_000,
        downloaded: 95_000_000,
        status: 'paused',
        kind: 'https',
        mode: 'segmented',
        category_id: 'cat-compressed',
        queue_id: null,
        max_connections: 8,
        speed_limit_bps: null,
        speed_bps: 0,
        created_at: Date.now() - 300_000,
        headers: {},
        segments: this.createMockSegments(148_000_000, 95_000_000, 8),
        post_action: { type: 'extract_archive' },
        tags: ['linux', 'kernel'],
        rating: 3,
        notes: 'Kernel archive paused for testing',
      },
      {
        id: 'dl-wallpaper-aurora',
        url: 'https://images.unsplash.com/photo-1531366936337-7c912a4589a7',
        final_url: 'https://images.unsplash.com/photo-1531366936337-7c912a4589a7?fm=png',
        mirrors: [],
        file_name: 'aurora_borealis_4k.png',
        dir: 'C:\\Users\\Mock\\Downloads\\Video',
        size: 18_420_000,
        downloaded: 18_420_000,
        status: 'completed',
        kind: 'https',
        mode: 'single',
        category_id: 'cat-video',
        queue_id: null,
        max_connections: 1,
        speed_limit_bps: null,
        speed_bps: 0,
        created_at: Date.now() - 600_000,
        completed_at: Date.now() - 580_000,
        headers: {},
        segments: [{ idx: 0, start: 0, end: 18_420_000 - 1, downloaded: 18_420_000, active: false, speed_bps: 0 }],
        post_action: { type: 'open_file' },
        tags: ['wallpaper', 'image'],
        rating: 5,
        notes: 'Downloaded high resolution wallpaper',
      },
      {
        id: 'dl-financial-report',
        url: 'https://example.com/reports/Q3_Annual_Report_2026.pdf',
        final_url: 'https://example.com/reports/Q3_Annual_Report_2026.pdf',
        mirrors: [],
        file_name: 'Q3_Annual_Report_2026.pdf',
        dir: 'C:\\Users\\Mock\\Downloads\\Documents',
        size: 4_350_000,
        downloaded: 4_350_000,
        status: 'completed',
        kind: 'https',
        mode: 'segmented',
        category_id: 'cat-documents',
        queue_id: null,
        max_connections: 2,
        speed_limit_bps: null,
        speed_bps: 0,
        created_at: Date.now() - 900_000,
        completed_at: Date.now() - 890_000,
        headers: {},
        segments: this.createMockSegments(4_350_000, 4_350_000, 2),
        post_action: { type: 'none' },
        tags: ['work', 'report'],
        rating: 0,
        notes: '',
      },
      {
        id: 'dl-broken-test',
        url: 'https://example.com/nonexistent-archive-404.zip',
        final_url: 'https://example.com/nonexistent-archive-404.zip',
        mirrors: [],
        file_name: 'nonexistent-archive-404.zip',
        dir: 'C:\\Users\\Mock\\Downloads\\Compressed',
        size: null,
        downloaded: 0,
        status: 'failed',
        kind: 'https',
        mode: 'single',
        category_id: 'cat-compressed',
        queue_id: null,
        max_connections: 1,
        speed_limit_bps: null,
        speed_bps: 0,
        error: 'HTTP 404: The requested resource does not exist on the remote server.',
        created_at: Date.now() - 1_200_000,
        headers: {},
        segments: [],
        post_action: { type: 'none' },
        tags: ['broken'],
        rating: 1,
        notes: 'Simulated 404 failure',
      },
    ];

    for (const d of mockDownloads) {
      d.revision = 1;
      this.downloadRevisions.set(d.id, 1);
    }

    const mockStats: DailyStats[] = [
      { date: '2026-11-09', bytes_down: 12_400_000_000, bytes_up: 500_000_000, downloads_count: 14 },
      { date: '2026-11-10', bytes_down: 8_200_000_000, bytes_up: 200_000_000, downloads_count: 8 },
      { date: '2026-11-11', bytes_down: 15_600_000_000, bytes_up: 800_000_000, downloads_count: 19 },
    ];

    return {
      downloads: mockDownloads,
      categories: defaultCategories,
      queues: defaultQueues,
      schedules: defaultSchedules,
      site_rules: [],
      stats_daily: mockStats,
      settings: defaultSettings,
      sniffed_media: [],
      portable_mode: false,
      data_dir: 'C:\\Users\\Mock\\AppData\\Roaming\\Fluxa',
    };
  }

  private createMockSegments(
    totalSize: number,
    totalDownloaded: number,
    count: number,
    totalSpeed: number = 0
  ): SegmentView[] {
    const segments: SegmentView[] = [];
    const chunkSize = Math.floor(totalSize / count);
    const overallRatio = totalSize > 0 ? Math.min(1, totalDownloaded / totalSize) : 0;

    for (let i = 0; i < count; i++) {
      const start = i * chunkSize;
      const end = i === count - 1 ? totalSize - 1 : (i + 1) * chunkSize - 1;
      const segLen = end - start + 1;
      // In IDM parallel segmentation, each connection downloads its chunk concurrently
      const jitter = (i % 2 === 0 ? 0.015 : -0.015) * (1 - overallRatio);
      const ratio = Math.max(0, Math.min(1, overallRatio + jitter));
      const segDownloaded = Math.min(segLen, Math.floor(segLen * ratio));
      const active = segDownloaded < segLen && totalDownloaded < totalSize;

      segments.push({
        idx: i,
        start,
        end,
        downloaded: segDownloaded,
        active,
        speed_bps: 0,
      });
    }

    // Ensure the sum of segment downloaded equals totalDownloaded exactly
    let sumDownloaded = segments.reduce((sum, s) => sum + s.downloaded, 0);
    const diff = totalDownloaded - sumDownloaded;
    if (diff !== 0 && segments.length > 0) {
      segments[0].downloaded = Math.max(0, Math.min(segments[0].end - segments[0].start + 1, segments[0].downloaded + diff));
    }

    // Distribute totalSpeed across active segments
    const activeSegments = segments.filter((s) => s.active);
    if (activeSegments.length > 0 && totalSpeed > 0) {
      const baseSpeed = Math.floor(totalSpeed / activeSegments.length);
      const remSpeed = totalSpeed - baseSpeed * activeSegments.length;
      activeSegments.forEach((s, idx) => {
        s.speed_bps = baseSpeed + (idx < remSpeed ? 1 : 0);
      });
    }

    return segments;
  }

  public getSnapshot(): InitialStateSnapshot {
    return this.snapshot;
  }

  public simulateTick(): void {
    if (typeof window !== 'undefined' && (window as any).__fluxaStore) {
      const storeDownloads = (window as any).__fluxaStore.getState?.()?.downloads;
      if (storeDownloads && Object.keys(storeDownloads).length > this.snapshot.downloads.length) {
        this.snapshot.downloads = Object.values(storeDownloads);
      }
    }

    const downloadingItems = this.snapshot.downloads.filter((d) => d.status === 'downloading');
    if (downloadingItems.length === 0) return;

    const diffs: ProgressDiff[] = [];
    let globalSpeed = 0;

    for (const item of downloadingItems) {
      if (!item.size) continue;

      const deltaBytes = Math.floor(item.speed_bps * 0.2);
      item.downloaded = Math.min(item.size, item.downloaded + deltaBytes);
      globalSpeed += item.speed_bps;

      const remainingBytes = item.size - item.downloaded;
      item.eta_secs = item.speed_bps > 0 ? Math.ceil(remainingBytes / item.speed_bps) : null;

      if (item.segments.length > 0) {
        const activeSegments = item.segments.filter((s) => s.downloaded < (s.end - s.start + 1));
        if (activeSegments.length > 0) {
          let remainingDelta = deltaBytes;
          const targetAdd = Math.floor(deltaBytes / activeSegments.length);

          for (let i = 0; i < activeSegments.length; i++) {
            const seg = activeSegments[i];
            const segCap = seg.end - seg.start + 1;
            const segRemaining = segCap - seg.downloaded;
            const toAdd = i === activeSegments.length - 1 ? remainingDelta : Math.min(targetAdd, remainingDelta);
            const addBytes = Math.min(segRemaining, toAdd);
            seg.downloaded += addBytes;
            remainingDelta -= addBytes;
            seg.active = seg.downloaded < segCap;
          }

          if (remainingDelta > 0) {
            for (const seg of activeSegments) {
              const segCap = seg.end - seg.start + 1;
              const canTake = Math.min(segCap - seg.downloaded, remainingDelta);
              seg.downloaded += canTake;
              remainingDelta -= canTake;
              seg.active = seg.downloaded < segCap;
              if (remainingDelta <= 0) break;
            }
          }

          // Exact sum check for segment bytes vs total downloaded
          const currentSum = item.segments.reduce((acc, s) => acc + s.downloaded, 0);
          const sumDiff = item.downloaded - currentSum;
          if (sumDiff !== 0) {
            for (const seg of item.segments) {
              const segCap = seg.end - seg.start + 1;
              if (sumDiff > 0 && seg.downloaded < segCap) {
                const take = Math.min(segCap - seg.downloaded, sumDiff);
                seg.downloaded += take;
                seg.active = seg.downloaded < segCap;
                break;
              } else if (sumDiff < 0 && seg.downloaded > 0) {
                const reduce = Math.min(seg.downloaded, -sumDiff);
                seg.downloaded -= reduce;
                seg.active = seg.downloaded < segCap;
                break;
              }
            }
          }

          // Distribute speed_bps so their sum equals item.speed_bps exactly
          const stillActive = item.segments.filter((s) => s.active);
          if (stillActive.length > 0) {
            const baseSpeed = Math.floor(item.speed_bps / stillActive.length);
            const remSpeed = item.speed_bps - baseSpeed * stillActive.length;
            stillActive.forEach((s, idx) => {
              s.speed_bps = baseSpeed + (idx < remSpeed ? 1 : 0);
            });
            item.segments.filter((s) => !s.active).forEach((s) => {
              s.speed_bps = 0;
            });
          } else {
            item.segments.forEach((s) => {
              s.speed_bps = 0;
            });
          }
        }
      }

      if (item.downloaded >= item.size) {
        item.status = 'completed';
        item.speed_bps = 0;
        item.eta_secs = null;
        item.completed_at = Date.now();
        item.segments.forEach((s) => {
          s.active = false;
          s.downloaded = s.end - s.start + 1;
          s.speed_bps = 0;
        });

        this.emit({
          event: 'download_completed_toast',
          payload: {
            id: item.id,
            file_name: item.file_name,
            dir: item.dir,
            size: item.size,
            is_image: /\.(png|jpe?g|webp|gif)$/i.test(item.file_name),
          },
        });
      }

      const rev = this.nextRevision(item.id, item.revision || 1);
      item.revision = rev;
      diffs.push({
        id: item.id,
        revision: rev,
        downloaded: item.downloaded,
        size: item.size,
        speed_bps: item.speed_bps,
        eta_secs: item.eta_secs,
        status: item.status,
        error: item.error,
        segments: item.segments,
      });
    }

    const batchPayload: ProgressBatchPayload = {
      timestamp_ms: Date.now(),
      global_speed_bps: globalSpeed,
      active_count: downloadingItems.filter((d) => d.status === 'downloading').length,
      diffs,
    };

    this.emit({ event: 'progress_batch', payload: batchPayload });
  }

  private startProgressSimulation() {
    if (typeof window === 'undefined') return;

    window.setInterval(() => {
      this.simulateTick();
    }, 200);
  }

  private emit(event: CoreEvent) {
    for (const sub of this.subscribers) {
      sub(event);
    }
  }

  subscribe(handler: (event: CoreEvent) => void): () => void {
    this.subscribers.add(handler);
    return () => {
      this.subscribers.delete(handler);
    };
  }

  async dispatch<K extends keyof CoreCommandMap>(
    ...args: DispatchArgs<K>
  ): Promise<CoreCommandMap[K]['result']> {
    const command = args[0];
    const payload = args[1] as unknown;

    switch (command) {
      case 'get_initial_state':
        return JSON.parse(JSON.stringify(this.snapshot)) as CoreCommandMap[K]['result'];

      case 'probe_url': {
        const { url } = payload as { url: string };
        const parsed = this.mockProbeUrl(url);
        return parsed as CoreCommandMap[K]['result'];
      }

      case 'add_download': {
        const req = payload as import('./types.gen').AddDownloadRequest;
        const newDl: DownloadItem = {
          id: `dl-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 6)}`,
          url: req.url,
          final_url: req.url,
          mirrors: req.mirrors ?? [],
          file_name: req.file_name || this.extractFilename(req.url),
          dir: req.dir || this.snapshot.settings.default_download_dir,
          size: req.known_size || 150_000_000,
          downloaded: 0,
          status: req.start_mode === 'save_for_later' ? 'paused' : req.start_mode === 'add_to_queue' ? 'queued' : 'downloading',
          kind: 'https',
          mode: 'segmented',
          category_id: req.category_id || 'cat-other',
          queue_id: req.queue_id || null,
          max_connections: req.max_connections || 8,
          speed_limit_bps: req.speed_limit_bps || null,
          speed_bps: req.start_mode === 'save_for_later' || req.start_mode === 'add_to_queue' ? 0 : 25_000_000,
          created_at: Date.now(),
          headers: req.headers || {},
          segments: this.createMockSegments(
            req.known_size || 150_000_000,
            0,
            req.max_connections || 8,
            req.start_mode === 'save_for_later' || req.start_mode === 'add_to_queue' ? 0 : 25_000_000
          ),
          post_action: req.post_action || { type: 'none' },
          tags: req.tags || [],
          rating: 0,
          notes: req.notes || '',
          revision: 1,
        };
        newDl.revision = this.nextRevision(newDl.id);
        this.snapshot.downloads.unshift(newDl);
        this.emit({ event: 'download_upserted', payload: newDl });
        return newDl as CoreCommandMap[K]['result'];
      }

      case 'add_batch': {
        const { requests } = payload as { requests: import('./types.gen').AddDownloadRequest[] };
        const results: DownloadItem[] = [];
        for (const req of requests) {
          const item = await this.dispatch('add_download', req);
          results.push(item);
        }
        return results as CoreCommandMap[K]['result'];
      }

      case 'pause_download': {
        const { id } = payload as { id: DownloadId };
        const item = this.snapshot.downloads.find((d) => d.id === id);
        if (item) {
          item.status = 'paused';
          item.speed_bps = 0;
          item.segments.forEach((s) => {
            s.active = false;
            s.speed_bps = 0;
          });
          item.revision = this.nextRevision(item.id);
          this.emit({ event: 'download_upserted', payload: item });
        }
        return { ok: true } as CoreCommandMap[K]['result'];
      }

      case 'resume_download': {
        const { id } = payload as { id: DownloadId };
        const item = this.snapshot.downloads.find((d) => d.id === id);
        if (item && item.status !== 'completed') {
          item.status = 'downloading';
          item.speed_bps = 22_000_000;
          item.segments.forEach((s) => {
            if (s.downloaded < s.end - s.start + 1) {
              s.active = true;
              s.speed_bps = Math.floor(22_000_000 / item.segments.length);
            }
          });
          item.revision = this.nextRevision(item.id);
          this.emit({ event: 'download_upserted', payload: item });
        }
        return { ok: true } as CoreCommandMap[K]['result'];
      }

      case 'pause_all': {
        for (const item of this.snapshot.downloads) {
          if (item.status === 'downloading') {
            item.status = 'paused';
            item.speed_bps = 0;
            item.segments.forEach((s) => { s.active = false; s.speed_bps = 0; });
            item.revision = this.nextRevision(item.id);
            this.emit({ event: 'download_upserted', payload: item });
          }
        }
        return { ok: true } as CoreCommandMap[K]['result'];
      }

      case 'resume_all': {
        for (const item of this.snapshot.downloads) {
          if (item.status === 'paused') {
            item.status = 'downloading';
            item.speed_bps = 18_000_000;
            item.segments.forEach((s) => {
              if (s.downloaded < s.end - s.start + 1) {
                s.active = true;
                s.speed_bps = 2_000_000;
              }
            });
            item.revision = this.nextRevision(item.id);
            this.emit({ event: 'download_upserted', payload: item });
          }
        }
        return { ok: true } as CoreCommandMap[K]['result'];
      }

      case 'cancel_download':
      case 'delete_download': {
        const { id } = payload as { id: DownloadId };
        this.snapshot.downloads = this.snapshot.downloads.filter((d) => d.id !== id);
        this.emit({ event: 'download_removed', payload: { id } });
        return { ok: true } as CoreCommandMap[K]['result'];
      }

      case 'retry_download': {
        const { id } = payload as { id: DownloadId };
        const item = this.snapshot.downloads.find((d) => d.id === id);
        if (item) {
          item.status = 'downloading';
          item.error = null;
          item.downloaded = 0;
          item.speed_bps = 20_000_000;
          item.segments = this.createMockSegments(item.size || 100_000_000, 0, item.max_connections, 20_000_000);
          item.revision = this.nextRevision(item.id);
          this.emit({ event: 'download_upserted', payload: item });
        }
        return { ok: true } as CoreCommandMap[K]['result'];
      }

      case 'restart_download': {
        const { id } = payload as { id: DownloadId };
        const item = this.snapshot.downloads.find((d) => d.id === id);
        if (item) {
          item.status = 'downloading';
          item.error = null;
          item.downloaded = 0;
          item.speed_bps = 20_000_000;
          item.segments = this.createMockSegments(item.size || 100_000_000, 0, item.max_connections, 20_000_000);
          item.revision = this.nextRevision(item.id);
          this.emit({ event: 'download_upserted', payload: item });
        }
        return { ok: true } as CoreCommandMap[K]['result'];
      }

      case 'update_download_meta': {
        const { id, tags, rating, notes, post_action } = payload as {
          id: DownloadId;
          tags?: string[];
          rating?: number;
          notes?: string;
          post_action?: PostDownloadAction;
        };
        const item = this.snapshot.downloads.find((d) => d.id === id);
        if (item) {
          if (tags !== undefined) item.tags = tags;
          if (rating !== undefined) item.rating = rating;
          if (notes !== undefined) item.notes = notes;
          if (post_action !== undefined) item.post_action = post_action;
          item.revision = this.nextRevision(item.id);
          this.emit({ event: 'download_upserted', payload: item });
        }
        return { ok: true } as CoreCommandMap[K]['result'];
      }

      case 'set_global_speed_limit': {
        const { limit_bps, enabled } = payload as { limit_bps: number | null; enabled: boolean };
        this.snapshot.settings.speed_limiter_enabled = enabled;
        this.snapshot.settings.global_speed_limit_bps = limit_bps;
        this.emit({ event: 'settings_updated', payload: this.snapshot.settings });
        return { ok: true } as CoreCommandMap[K]['result'];
      }

      case 'update_settings': {
        this.snapshot.settings = { ...this.snapshot.settings, ...(payload as AppSettings) };
        this.emit({ event: 'settings_updated', payload: this.snapshot.settings });
        return this.snapshot.settings as CoreCommandMap[K]['result'];
      }

      case 'upsert_category': {
        const cat = payload as Category;
        const idx = this.snapshot.categories.findIndex((c) => c.id === cat.id);
        if (idx >= 0) {
          this.snapshot.categories[idx] = cat;
        } else {
          this.snapshot.categories.push(cat);
        }
        return this.snapshot.categories as CoreCommandMap[K]['result'];
      }

      case 'delete_category': {
        const { id } = payload as { id: string };
        this.snapshot.categories = this.snapshot.categories.filter((c) => c.id !== id);
        return this.snapshot.categories as CoreCommandMap[K]['result'];
      }

      case 'upsert_queue': {
        const q = payload as QueueConfig;
        const idx = this.snapshot.queues.findIndex((item) => item.id === q.id);
        if (idx >= 0) {
          this.snapshot.queues[idx] = q;
        } else {
          this.snapshot.queues.push(q);
        }
        return this.snapshot.queues as CoreCommandMap[K]['result'];
      }

      case 'delete_queue': {
        const { id } = payload as { id: string };
        if (id === 'main') {
          throw new Error('Main Queue cannot be deleted');
        }
        this.snapshot.queues = this.snapshot.queues.filter((item) => item.id !== id);
        this.snapshot.downloads.forEach((d) => {
          if (d.queue_id === id) {
            d.queue_id = 'main';
            d.revision = this.nextRevision(d.id, d.revision);
            this.emit({ event: 'download_upserted', payload: d });
          }
        });
        return this.snapshot.queues as CoreCommandMap[K]['result'];
      }

      case 'move_download_to_queue': {
        const { id, queue_id } = payload as { id: DownloadId; queue_id: string };
        const item = this.snapshot.downloads.find((d) => d.id === id);
        if (item) {
          item.queue_id = queue_id;
          item.revision = this.nextRevision(item.id, item.revision);
          this.emit({ event: 'download_upserted', payload: item });
        }
        return { ok: true } as CoreCommandMap[K]['result'];
      }

      case 'reorder_queue': {
        return { ok: true } as CoreCommandMap[K]['result'];
      }

      case 'start_queue': {
        const { queue_id } = payload as { queue_id: string };
        const q = this.snapshot.queues.find((item) => item.id === queue_id);
        const limit = q ? q.max_parallel : 4;
        let started = 0;
        for (const d of this.snapshot.downloads) {
          if (d.queue_id === queue_id && d.status === 'queued' && started < limit) {
            d.status = 'downloading';
            d.speed_bps = 5_000_000;
            d.revision = this.nextRevision(d.id, d.revision);
            this.emit({ event: 'download_upserted', payload: d });
            started++;
          }
        }
        return { ok: true } as CoreCommandMap[K]['result'];
      }

      case 'stop_queue': {
        const { queue_id } = payload as { queue_id: string };
        for (const d of this.snapshot.downloads) {
          if (d.queue_id === queue_id && d.status === 'downloading') {
            d.status = 'paused';
            d.speed_bps = 0;
            d.revision = this.nextRevision(d.id, d.revision);
            this.emit({ event: 'download_upserted', payload: d });
          }
        }
        return { ok: true } as CoreCommandMap[K]['result'];
      }

      case 'cancel_finish_action_countdown': {
        this.emit({ event: 'schedule_countdown_cancelled' });
        return { ok: true } as CoreCommandMap[K]['result'];
      }

      case 'trigger_finish_action': {
        const { action, countdown_seconds } = payload as { action: any; countdown_seconds?: number };
        this.emit({
          event: 'schedule_countdown_started',
          payload: { action, seconds_remaining: countdown_seconds || 60 },
        });
        return { ok: true } as CoreCommandMap[K]['result'];
      }

      case 'upsert_schedule': {
        const s = payload as ScheduleConfig;
        const idx = this.snapshot.schedules.findIndex((item) => item.id === s.id);
        if (idx >= 0) {
          this.snapshot.schedules[idx] = s;
        } else {
          this.snapshot.schedules.push(s);
        }
        return this.snapshot.schedules as CoreCommandMap[K]['result'];
      }

      case 'delete_schedule': {
        const { id } = payload as { id: string };
        this.snapshot.schedules = this.snapshot.schedules.filter((item) => item.id !== id);
        return this.snapshot.schedules as CoreCommandMap[K]['result'];
      }

      case 'expand_batch_pattern': {
        const { pattern } = payload as { pattern: string };
        const results = this.expandPattern(pattern);
        return results as CoreCommandMap[K]['result'];
      }

      case 'import_external_urls': {
        const { format, content } = payload as { format: string; content: string };
        const fmt = (format || 'txt').toLowerCase();
        const urls: string[] = [];
        if (fmt === 'json') {
          try {
            const parsed = JSON.parse(content);
            const list = Array.isArray(parsed)
              ? parsed
              : Array.isArray(parsed?.downloads)
              ? parsed.downloads
              : Array.isArray(parsed?.urls)
              ? parsed.urls
              : [];
            for (const entry of list) {
              const u = typeof entry === 'string' ? entry : typeof entry?.url === 'string' ? entry.url : '';
              if (/^(https?|ftp):\/\/|^magnet:/i.test(u.trim())) {
                urls.push(u.trim());
              }
            }
          } catch {
            throw new Error('Invalid JSON import file');
          }
        } else {
          for (const rawLine of (content || '').split(/\r?\n/)) {
            const line = rawLine.trim();
            if (!line || line.startsWith('#') || line === '<' || line === '>') continue;
            if (/^(https?|ftp):\/\/|^magnet:/i.test(line)) {
              urls.push(line);
            }
          }
        }
        return urls as CoreCommandMap[K]['result'];
      }

      case 'preview_site_grabber': {
        const req = payload as import('./types.gen').SiteGrabberRequest;
        let origin = 'https://example.com';
        try {
          origin = new URL(req.start_url).origin;
        } catch {
          throw new Error('Invalid start URL');
        }
        const candidates: import('./types.gen').GrabbedFileCandidate[] = [
          {
            url: `${origin}/releases/fluxa-setup-v2.0.zip`,
            file_name: 'fluxa-setup-v2.0.zip',
            depth: 1,
            content_type: 'application/zip',
            size: 48_500_000,
            category_id: 'cat-compressed',
            selected: true,
          },
          {
            url: `${origin}/media/demo-walkthrough.mp4`,
            file_name: 'demo-walkthrough.mp4',
            depth: 1,
            content_type: 'video/mp4',
            size: 124_000_000,
            category_id: 'cat-video',
            selected: true,
          },
          {
            url: `${origin}/docs/manual-2026.pdf`,
            file_name: 'manual-2026.pdf',
            depth: 1,
            content_type: 'application/pdf',
            size: 3_200_000,
            category_id: 'cat-documents',
            selected: true,
          },
          {
            url: `${origin}/audio/soundtrack.mp3`,
            file_name: 'soundtrack.mp3',
            depth: 2,
            content_type: 'audio/mpeg',
            size: 8_400_000,
            category_id: 'cat-music',
            selected: true,
          },
          {
            url: `${origin}/images/architecture.png`,
            file_name: 'architecture.png',
            depth: 2,
            content_type: 'image/png',
            size: 1_900_000,
            category_id: 'cat-other',
            selected: true,
          },
        ];
        const allowed = (req.allowed_extensions || []).map((e) => e.replace(/^\./, '').toLowerCase()).filter(Boolean);
        const maxDepth = Math.max(1, Math.min(3, req.max_depth || 1));
        const maxFiles = Math.max(1, Math.min(500, req.max_files || 500));
        const filtered = candidates
          .filter((c) => c.depth <= maxDepth)
          .filter((c) => {
            if (allowed.length === 0) return true;
            const ext = c.file_name.split('.').pop()?.toLowerCase() || '';
            return allowed.includes(ext);
          })
          .slice(0, maxFiles);
        return filtered as CoreCommandMap[K]['result'];
      }

      case 'search_downloads': {
        const { query } = payload as { query: string };
        const q = query.toLowerCase();
        const results = this.snapshot.downloads.filter(
          (d) =>
            d.file_name.toLowerCase().includes(q) ||
            d.url.toLowerCase().includes(q) ||
            d.tags.some((t) => t.toLowerCase().includes(q)) ||
            d.notes.toLowerCase().includes(q)
        );
        return results as CoreCommandMap[K]['result'];
      }

      case 'compute_file_checksum': {
        const { algo } = payload as { id: DownloadId; algo: import('./types.gen').ChecksumAlgo };
        return {
          algo,
          checksum: 'e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855',
        } as CoreCommandMap[K]['result'];
      }

      case 'verify_checksum': {
        const { id, algo, expected } = payload as {
          id: DownloadId;
          algo: import('./types.gen').ChecksumAlgo;
          expected?: string | null;
        };
        const mockHashes: Record<string, string> = {
          md5: 'd41d8cd98f00b204e9800998ecf8427e',
          sha1: 'da39a3ee5e6b4b0d3255bfef95601890afd80709',
          sha256: 'e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855',
          sha512: 'cf83e1357eefb8bdf1542850d66d8007d620e4050b5715dc83f4a921d36ce9ce47d0d13c5d85f2b0ff8318d2877eec2f63b931bd47417a81a538327af927da3e',
        };
        const actual = mockHashes[algo] || mockHashes.sha256;
        const item = this.snapshot.downloads.find((d) => d.id === id);
        const effExpected =
          (expected && expected.trim()) ||
          (item?.expected_checksum && item.expected_checksum.trim()) ||
          null;
        const matched = effExpected ? effExpected.toLowerCase() === actual.toLowerCase() : null;
        if (item) {
          item.checksum_algo = algo;
          item.expected_checksum = effExpected;
          item.computed_checksum = actual;
          item.revision = this.nextRevision(item.id);
          this.emit({ event: 'download_upserted', payload: item });
        }
        return {
          algo,
          actual,
          expected: effExpected,
          matched,
        } as CoreCommandMap[K]['result'];
      }

      case 'check_weekly_release': {
        return {
          update_available: false,
          latest_version: '1.0.0',
        } as CoreCommandMap[K]['result'];
      }

      case 'get_stats': {
        const now = new Date();
        const dailyMap = new Map(this.snapshot.stats_daily.map((d) => [d.date, d]));
        const daily_history: import('./types.gen').DailyStats[] = [];
        for (let i = 6; i >= 0; i--) {
          const d = new Date(now.getTime() - i * 86_400_000);
          const key = d.toISOString().slice(0, 10);
          const existing = dailyMap.get(key);
          daily_history.push(
            existing || {
              date: key,
              bytes_down: i === 0 ? 1_250_000_000 : (7 - i) * 380_000_000,
              bytes_up: 0,
              downloads_count: i === 0 ? 3 : 2,
            }
          );
        }
        const todayEntry = daily_history[daily_history.length - 1];
        const catMap = new Map<string, { count: number; total_bytes: number }>();
        let completedBytes = 0;
        let completedCount = 0;
        for (const dl of this.snapshot.downloads) {
          if (dl.status === 'completed') {
            const bytes = Math.max(dl.downloaded, dl.size || 0);
            completedBytes += bytes;
            completedCount += 1;
            const prev = catMap.get(dl.category_id) || { count: 0, total_bytes: 0 };
            catMap.set(dl.category_id, { count: prev.count + 1, total_bytes: prev.total_bytes + bytes });
          }
        }
        const category_breakdown: import('./types.gen').CategoryStat[] = Array.from(catMap.entries())
          .map(([catId, agg]) => {
            const cat = this.snapshot.categories.find((c) => c.id === catId);
            return {
              category_id: catId,
              category_name: cat?.name || catId,
              color: cat?.color || '#7C5CFF',
              count: agg.count,
              total_bytes: agg.total_bytes,
            };
          })
          .sort((a, b) => b.total_bytes - a.total_bytes);
        const dailyTotalBytes = daily_history.reduce((s, d) => s + d.bytes_down, 0);
        const dailyTotalCount = daily_history.reduce((s, d) => s + d.downloads_count, 0);
        return {
          total_downloaded_bytes: Math.max(dailyTotalBytes, completedBytes),
          total_completed_count: Math.max(dailyTotalCount, completedCount),
          today_bytes: todayEntry.bytes_down,
          today_count: todayEntry.downloads_count,
          peak_speed_bps: 42_500_000,
          category_breakdown,
          daily_history,
        } as CoreCommandMap[K]['result'];
      }

      case 'open_folder': {
        const { path } = payload as { path: string };
        console.log(`[MockCoreClient] open_folder: ${path}`);
        return { ok: true } as CoreCommandMap[K]['result'];
      }

      case 'open_file': {
        const { path } = payload as { path: string };
        console.log(`[MockCoreClient] open_file: ${path}`);
        return { ok: true } as CoreCommandMap[K]['result'];
      }

      case 'log_client_error': {
        const { message, stack } = (payload || {}) as { message: string; stack?: string };
        console.error('[MockCoreClient: UI Client Error]', message, stack);
        return { ok: true } as CoreCommandMap[K]['result'];
      }

      default:
        return { ok: true } as CoreCommandMap[K]['result'];
    }
  }

  private mockProbeUrl(url: string): ProbeResult {
    const filename = this.extractFilename(url);
    const ext = filename.split('.').pop()?.toLowerCase() || '';
    let category = 'cat-other';
    if (url.toLowerCase().startsWith('magnet:') || ['torrent'].includes(ext)) category = 'cat-torrents';
    else if (['zip', 'rar', '7z', 'tar', 'gz'].includes(ext)) category = 'cat-compressed';
    else if (['pdf', 'docx', 'xlsx', 'txt'].includes(ext)) category = 'cat-documents';
    else if (['mp3', 'flac', 'wav', 'aac'].includes(ext)) category = 'cat-music';
    else if (['mp4', 'mkv', 'webm', 'mov'].includes(ext)) category = 'cat-video';
    else if (['exe', 'msi', 'iso', 'apk'].includes(ext)) category = 'cat-programs';

    return {
      url,
      final_url: url,
      file_name: filename,
      content_type: 'application/octet-stream',
      size: 420_000_000,
      accept_ranges: true,
      etag: '"probe-mock-etag-12345"',
      last_modified: new Date().toUTCString(),
      mode: 'segmented',
      kind: url.startsWith('magnet:') ? 'magnet' : url.endsWith('.torrent') ? 'torrent' : 'https',
      suggested_category_id: category,
      suggested_dir: this.snapshot.settings.default_download_dir,
      media_formats: [],
      torrent_files: [],
    };
  }

  private extractFilename(url: string): string {
    try {
      const u = new URL(url);
      const pathname = u.pathname;
      const base = pathname.split('/').filter(Boolean).pop();
      return base ? decodeURIComponent(base) : 'download.bin';
    } catch {
      return 'download.bin';
    }
  }

  private expandPattern(pattern: string): string[] {
    const numMatch = pattern.match(/\[(\d+)-(\d+)\]/);
    if (numMatch) {
      const startStr = numMatch[1];
      const endStr = numMatch[2];
      const start = parseInt(startStr, 10);
      const end = parseInt(endStr, 10);
      const pad = startStr.length;
      const results: string[] = [];
      const step = start <= end ? 1 : -1;
      for (let i = start; start <= end ? i <= end : i >= end; i += step) {
        const numStr = String(i).padStart(pad, '0');
        results.push(pattern.replace(numMatch[0], numStr));
      }
      return results;
    }
    const alphaMatch = pattern.match(/\[([a-zA-Z])-([a-zA-Z])\]/);
    if (alphaMatch) {
      const start = alphaMatch[1].charCodeAt(0);
      const end = alphaMatch[2].charCodeAt(0);
      const results: string[] = [];
      const step = start <= end ? 1 : -1;
      for (let c = start; start <= end ? c <= end : c >= end; c += step) {
        results.push(pattern.replace(alphaMatch[0], String.fromCharCode(c)));
      }
      return results;
    }
    return [pattern];
  }

  async revealInFolder(path: string, downloadId?: string): Promise<void> {
    console.log(`[MockCoreClient] revealInFolder: ${path}`);
    await this.dispatch('open_folder', { path, download_id: downloadId });
  }

  async openFile(path: string, downloadId?: string): Promise<void> {
    console.log(`[MockCoreClient] openFile: ${path}`);
    await this.dispatch('open_file', { path, download_id: downloadId });
  }

  async pickDirectory(): Promise<string | null> {
    return 'C:\\Users\\Mock\\Downloads';
  }
}

// ---------------------------------------------------------------------------
// Singleton core client accessor
// ---------------------------------------------------------------------------
let instance: CoreClient | null = null;

export function setCoreClient(client: CoreClient | null): void {
  instance = client;
}

export function getCoreClient(): CoreClient {
  if (!instance) {
    if (isTauriEnvironment()) {
      instance = new TauriCoreClient();
    } else {
      instance = new MockCoreClient();
    }
  }
  return instance;
}

export const coreClient: CoreClient = {
  get isMock() {
    return getCoreClient().isMock;
  },
  dispatch(...args: any[]) {
    return (getCoreClient().dispatch as any)(...args);
  },
  subscribe(handler) {
    return getCoreClient().subscribe(handler);
  },
  async revealInFolder(path: string, downloadId?: string): Promise<void> {
    try {
      await this.dispatch('open_folder', { path, download_id: downloadId });
    } catch (err) {
      console.error('[Tauri] revealInFolder failed:', err);
      const msg = err instanceof Error ? err.message : String(err);
      try {
        const { useFluxaStore } = await import('../store/useFluxaStore');
        useFluxaStore.getState().showErrorToast(msg, 'Open Folder Failed');
      } catch {}
      throw err;
    }
  },
  async openFile(path: string, downloadId?: string): Promise<void> {
    try {
      await this.dispatch('open_file', { path, download_id: downloadId });
    } catch (err) {
      console.error('[Tauri] openFile failed:', err);
      const msg = err instanceof Error ? err.message : String(err);
      try {
        const { useFluxaStore } = await import('../store/useFluxaStore');
        useFluxaStore.getState().showErrorToast(msg, 'Open File Failed');
      } catch {}
      throw err;
    }
  },
  pickDirectory() {
    return getCoreClient().pickDirectory();
  },
  getSnapshot() {
    return getCoreClient().getSnapshot?.();
  },
  simulateTick() {
    return getCoreClient().simulateTick?.();
  },
};

