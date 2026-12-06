import { create } from 'zustand';
import {
  DownloadId,
  DownloadItem,
  DownloadStatus,
  Category,
  QueueConfig,
  ScheduleConfig,
  FinishScheduleAction,
  AppSettings,
  DailyStats,
  ThemeMode,
  CoreEvent,
  ProgressBatchPayload,
  ProgressDiff,
  AddDownloadRequest,
  ConflictPolicy,
} from '../lib/types.gen';
import { coreClient } from '../lib/coreClient';
import { formatErrorMessage } from '../lib/formatters';

export type FilterKind =
  | { type: 'all' }
  | { type: 'status'; status: DownloadStatus }
  | { type: 'category'; categoryId: string }
  | { type: 'queue'; queueId: string };

export interface ToastItem {
  id: string;
  type?: 'complete' | 'error' | 'clipboard';
  title?: string;
  message?: string;
  downloadId?: DownloadId;
  fileName?: string;
  dir?: string;
  size?: number;
  isImage?: boolean;
  clipboardUrl?: string;
  createdAt: number;
}

export interface ConfirmDialogState {
  isOpen: boolean;
  title: string;
  message: string;
  confirmLabel: string;
  danger?: boolean;
  onConfirm: (() => Promise<void> | void) | null;
}

export interface RefreshLinkDialogState {
  isOpen: boolean;
  downloadId: DownloadId | null;
  fileName: string;
  currentUrl: string;
}

export function resolveEffectiveTheme(theme: ThemeMode): 'dark' | 'light' {
  if (theme === 'dark' || theme === 'light') return theme;
  if (typeof window !== 'undefined' && typeof window.matchMedia === 'function') {
    return window.matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light';
  }
  return 'dark';
}

let systemThemeCleanup: (() => void) | null = null;

export function applyEffectiveTheme(theme: ThemeMode): 'dark' | 'light' {
  const effective = resolveEffectiveTheme(theme);
  if (typeof document !== 'undefined') {
    document.documentElement.dataset.theme = effective;
  }
  if (systemThemeCleanup) {
    systemThemeCleanup();
    systemThemeCleanup = null;
  }
  if (theme === 'system' && typeof window !== 'undefined' && typeof window.matchMedia === 'function') {
    const mq = window.matchMedia('(prefers-color-scheme: dark)');
    const onChange = (e: MediaQueryListEvent) => {
      if (typeof document !== 'undefined') {
        document.documentElement.dataset.theme = e.matches ? 'dark' : 'light';
      }
    };
    if (typeof mq.addEventListener === 'function') {
      mq.addEventListener('change', onChange);
      systemThemeCleanup = () => mq.removeEventListener('change', onChange);
    }
  }
  return effective;
}

/** Shared filtered download IDs selector used by DownloadList, selectAll, and Shift+Click range selection. */
export function getFilteredDownloadIds(state: {
  downloadIds: DownloadId[];
  downloads: Record<DownloadId, DownloadItem>;
  activeFilter: FilterKind;
  searchQuery: string;
}): DownloadId[] {
  const { downloadIds, downloads, activeFilter, searchQuery } = state;
  const query = searchQuery.trim().toLowerCase();
  const result: DownloadId[] = [];
  for (let i = 0; i < downloadIds.length; i++) {
    const id = downloadIds[i];
    const item = downloads[id];
    if (!item) continue;

    if (activeFilter.type === 'status') {
      if (activeFilter.status === 'failed') {
        if (
          item.status !== 'failed' &&
          item.status !== 'needs_decision' &&
          item.status !== 'link_expired'
        ) {
          continue;
        }
      } else if (activeFilter.status === 'downloading') {
        if (
          item.status !== 'downloading' &&
          item.status !== 'probing' &&
          item.status !== 'merging' &&
          item.status !== 'verifying' &&
          item.status !== 'retrying'
        ) {
          continue;
        }
      } else if (item.status !== activeFilter.status) {
        continue;
      }
    } else if (activeFilter.type === 'category') {
      const target = activeFilter.categoryId.replace(/^cat-/, '');
      const itemCat = (item.category_id || '').replace(/^cat-/, '');
      if (itemCat !== target) continue;
    } else if (activeFilter.type === 'queue') {
      if (item.queue_id !== activeFilter.queueId) continue;
    }

    if (query) {
      const hay = `${item.file_name} ${item.url} ${item.notes || ''} ${(item.tags || []).join(' ')}`.toLowerCase();
      if (!hay.includes(query)) continue;
    }

    result.push(id);
  }
  return result;
}

function pruneDrainedStartedQueues(
  startedQueueIds: Record<string, boolean>,
  downloads: Record<DownloadId, DownloadItem>
): Record<string, boolean> {
  let changed = false;
  const next = { ...startedQueueIds };
  for (const qid of Object.keys(next)) {
    if (!next[qid]) continue;
    let hasRunningOrQueued = false;
    for (const id in downloads) {
      const d = downloads[id];
      if (
        d &&
        d.queue_id === qid &&
        (d.status === 'downloading' ||
          d.status === 'queued' ||
          d.status === 'retrying' ||
          d.status === 'probing' ||
          d.status === 'merging' ||
          d.status === 'verifying')
      ) {
        hasRunningOrQueued = true;
        break;
      }
    }
    if (!hasRunningOrQueued) {
      next[qid] = false;
      changed = true;
    }
  }
  return changed ? next : startedQueueIds;
}

export interface SidebarCounts {
  all: number;
  downloading: number;
  queued: number;
  completed: number;
  failed: number;
  categoryCounts: Record<string, number>;
  queueCounts: Record<string, number>;
}

export const DEFAULT_SIDEBAR_COUNTS: SidebarCounts = {
  all: 0,
  downloading: 0,
  queued: 0,
  completed: 0,
  failed: 0,
  categoryCounts: {},
  queueCounts: {},
};

export function computeSidebarCounts(downloads: Record<DownloadId, DownloadItem>): SidebarCounts {
  const all = Object.values(downloads);
  let downloading = 0;
  let queued = 0;
  let completed = 0;
  let failed = 0;
  const categoryCounts: Record<string, number> = {};
  const queueCounts: Record<string, number> = {};

  for (let i = 0; i < all.length; i++) {
    const item = all[i];
    if (
      item.status === 'downloading' ||
      item.status === 'probing' ||
      item.status === 'merging' ||
      item.status === 'verifying' ||
      item.status === 'retrying'
    ) {
      downloading++;
    } else if (item.status === 'queued') {
      queued++;
    } else if (item.status === 'completed') {
      completed++;
    } else if (
      item.status === 'failed' ||
      item.status === 'needs_decision' ||
      item.status === 'link_expired'
    ) {
      failed++;
    }

    if (item.category_id) {
      categoryCounts[item.category_id] = (categoryCounts[item.category_id] || 0) + 1;
    }
    if (item.queue_id) {
      queueCounts[item.queue_id] = (queueCounts[item.queue_id] || 0) + 1;
    }
  }

  return {
    all: all.length,
    downloading,
    queued,
    completed,
    failed,
    categoryCounts,
    queueCounts,
  };
}

export function computeActiveMetrics(downloads: Record<DownloadId, DownloadItem>): {
  globalSpeedBps: number;
  activeCount: number;
} {
  let globalSpeedBps = 0;
  let activeCount = 0;
  for (const id in downloads) {
    const item = downloads[id];
    if (item && item.status === 'downloading') {
      activeCount++;
      globalSpeedBps += item.speed_bps || 0;
    }
  }
  return { globalSpeedBps, activeCount };
}

interface FluxaState {
  // Data
  downloads: Record<DownloadId, DownloadItem>;
  downloadIds: DownloadId[];
  sidebarCounts: SidebarCounts;
  categories: Category[];
  queues: QueueConfig[];
  schedules: ScheduleConfig[];
  settings: AppSettings;
  stats: DailyStats[];
  toasts: ToastItem[];
  updateNotice: { latest_version: string; release_url: string } | null;

  // Global telemetry
  globalSpeedBps: number;
  activeCount: number;

  // UI State
  activeFilter: FilterKind;
  searchQuery: string;
  selectedIds: DownloadId[];
  activeDrawerId: DownloadId | null;
  sidebarCollapsed: boolean;
  addDialogOpen: boolean;
  settingsOpen: boolean;
  schedulerOpen: boolean;
  siteGrabberOpen: boolean;
  statsOpen: boolean;
  activeSchedulerQueueId: string | null;
  countdownActive: boolean;
  countdownAction: FinishScheduleAction | null;
  countdownSecondsRemaining: number;
  theme: ThemeMode;
  compactDensity: boolean;
  initialized: boolean;
  startedQueueIds: Record<string, boolean>;

  // Actions
  init: () => Promise<void>;
  setActiveFilter: (filter: FilterKind) => void;
  setSearchQuery: (query: string) => void;
  selectDownload: (id: DownloadId, multi?: boolean, range?: boolean) => void;
  selectAll: () => void;
  clearSelection: () => void;
  openDrawer: (id: DownloadId) => void;
  closeDrawer: () => void;
  toggleSidebar: () => void;
  pendingCaptureRequest: AddDownloadRequest | null;
  openAddDialogWithRequest: (req: AddDownloadRequest) => void;
  clearPendingCaptureRequest: () => void;
  setAddDialogOpen: (open: boolean) => void;
  setSettingsOpen: (open: boolean) => void;
  setSchedulerOpen: (open: boolean, queueId?: string | null) => void;
  setSiteGrabberOpen: (open: boolean) => void;
  setStatsOpen: (open: boolean) => void;
  partialMissingDialog: {
    isOpen: boolean;
    downloadId: string | null;
    fileName: string;
  };
  openPartialMissingDialog: (id: DownloadId, fileName: string) => void;
  closePartialMissingDialog: () => void;
  confirmDialog: ConfirmDialogState;
  openConfirmDialog: (opts: Omit<ConfirmDialogState, 'isOpen'>) => void;
  closeConfirmDialog: () => void;
  refreshLinkDialog: RefreshLinkDialogState;
  openRefreshLinkDialog: (id: DownloadId, fileName: string, currentUrl: string) => void;
  closeRefreshLinkDialog: () => void;
  setTheme: (theme: ThemeMode) => void;
  setCompactDensity: (compact: boolean) => void;
  syncSavedSettings: (settings: AppSettings) => void;
  dismissUpdateNotice: () => void;
  dismissToast: (id: string) => void;
  showErrorToast: (message: string, title?: string) => void;
  handleCoreEvent: (event: CoreEvent) => void;

  // Schedule Operations
  upsertSchedule: (schedule: ScheduleConfig, queueId?: string) => Promise<void>;
  deleteSchedule: (id: string) => Promise<void>;
  cancelCountdown: () => Promise<void>;
  triggerFinishAction: (action: FinishScheduleAction, seconds?: number) => Promise<void>;

  // Core Commands
  pauseDownload: (id: DownloadId) => Promise<void>;
  resumeDownload: (id: DownloadId) => Promise<void>;
  restartDownload: (id: DownloadId) => Promise<void>;
  cancelDownload: (id: DownloadId, deleteFile?: boolean) => Promise<void>;
  deleteDownload: (id: DownloadId, deleteDisk?: boolean) => Promise<void>;
  retryDownload: (id: DownloadId) => Promise<void>;
  resolveConflict: (id: DownloadId, policy: ConflictPolicy) => Promise<void>;
  resolveRemoteChanged: (id: DownloadId, restartFromScratch: boolean) => Promise<void>;
  refreshExpiredLink: (id: DownloadId, newUrl: string) => Promise<void>;
  pauseAll: () => Promise<void>;
  resumeAll: () => Promise<void>;
  toggleSpeedLimiter: () => Promise<void>;

  // Queue Operations
  createQueue: (name: string, maxParallel?: number) => Promise<QueueConfig>;
  renameQueue: (id: string, name: string) => Promise<void>;
  deleteQueue: (id: string) => Promise<void>;
  updateQueueMaxParallel: (id: string, maxParallel: number) => Promise<void>;
  startQueue: (id: string) => Promise<void>;
  stopQueue: (id: string) => Promise<void>;
  moveDownloadToQueue: (downloadId: DownloadId, targetQueueId: string) => Promise<void>;
  reorderQueue: (queueId: string, orderedIds: DownloadId[]) => Promise<void>;
}

let isStoreInitializing = false;
let unsubscribeCoreEvents: (() => void) | null = null;
let pendingDiffs: ProgressBatchPayload | null = null;
let rafHandle = 0;
const removedTombstones = new Set<string>();

export const useFluxaStore = create<FluxaState>((set, get) => ({
  downloads: {},
  downloadIds: [],
  sidebarCounts: DEFAULT_SIDEBAR_COUNTS,
  categories: [],
  queues: [],
  schedules: [],
  settings: {
    default_download_dir: '',
    temp_dir: '',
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
    default_queue_id: 'main',
    default_post_queue_action: { type: 'none' },
  },
  stats: [],
  toasts: [],
  updateNotice: null,

  globalSpeedBps: 0,
  activeCount: 0,

  activeFilter: { type: 'all' },
  searchQuery: '',
  selectedIds: [],
  activeDrawerId: null,
  sidebarCollapsed: false,
  pendingCaptureRequest: null,
  addDialogOpen: false,
  openAddDialogWithRequest: (req: AddDownloadRequest) => {
    set({ pendingCaptureRequest: req, addDialogOpen: true });
  },
  clearPendingCaptureRequest: () => {
    set({ pendingCaptureRequest: null });
  },
  settingsOpen: false,
  schedulerOpen: false,
  siteGrabberOpen: false,
  statsOpen: false,
  activeSchedulerQueueId: null,
  countdownActive: false,
  countdownAction: null,
  countdownSecondsRemaining: 0,
  partialMissingDialog: {
    isOpen: false,
    downloadId: null,
    fileName: '',
  },
  openPartialMissingDialog: (id: DownloadId, fileName: string) => {
    set({ partialMissingDialog: { isOpen: true, downloadId: id, fileName } });
  },
  closePartialMissingDialog: () => {
    set({ partialMissingDialog: { isOpen: false, downloadId: null, fileName: '' } });
  },
  confirmDialog: {
    isOpen: false,
    title: '',
    message: '',
    confirmLabel: 'Confirm',
    danger: false,
    onConfirm: null,
  },
  openConfirmDialog: (opts) => {
    set({ confirmDialog: { isOpen: true, ...opts } });
  },
  closeConfirmDialog: () => {
    set({
      confirmDialog: {
        isOpen: false,
        title: '',
        message: '',
        confirmLabel: 'Confirm',
        danger: false,
        onConfirm: null,
      },
    });
  },
  refreshLinkDialog: {
    isOpen: false,
    downloadId: null,
    fileName: '',
    currentUrl: '',
  },
  openRefreshLinkDialog: (id: DownloadId, fileName: string, currentUrl: string) => {
    set({
      refreshLinkDialog: { isOpen: true, downloadId: id, fileName, currentUrl },
    });
  },
  closeRefreshLinkDialog: () => {
    set({
      refreshLinkDialog: { isOpen: false, downloadId: null, fileName: '', currentUrl: '' },
    });
  },
  theme: 'dark',
  compactDensity: false,
  initialized: false,
  startedQueueIds: {},
  handleCoreEvent: () => {},

  init: async () => {
    if (get().initialized || isStoreInitializing) return;
    isStoreInitializing = true;

    try {
      // Wait for Tauri event listener (or lazy mock) to be bound BEFORE requesting initial state
      await coreClient.waitUntilReady?.();

      const snapshot = await coreClient.dispatch('get_initial_state');
      const downloadsMap: Record<DownloadId, DownloadItem> = {};
      const ids: DownloadId[] = [];

      for (const item of snapshot.downloads) {
        downloadsMap[item.id] = item;
        ids.push(item.id);
      }

      applyEffectiveTheme(snapshot.settings.theme);

      const initialMetrics = computeActiveMetrics(downloadsMap);
      const firstPendingCapture =
        Array.isArray(snapshot.pending_captures) && snapshot.pending_captures.length > 0
          ? snapshot.pending_captures[0]
          : null;

      set({
        downloads: downloadsMap,
        downloadIds: ids,
        sidebarCounts: computeSidebarCounts(downloadsMap),
        globalSpeedBps: initialMetrics.globalSpeedBps,
        activeCount: initialMetrics.activeCount,
        categories: snapshot.categories,
        queues: snapshot.queues,
        schedules: snapshot.schedules,
        settings: snapshot.settings,
        stats: snapshot.stats_daily,
        theme: snapshot.settings.theme,
        compactDensity: snapshot.settings.compact_density,
        initialized: true,
        ...(firstPendingCapture
          ? { pendingCaptureRequest: firstPendingCapture, addDialogOpen: true }
          : {}),
      });

      // rAF-batch accumulator: coalesce all progress_batch events that arrive
      // within a single animation frame into one Zustand setState call.
      pendingDiffs = null;
      rafHandle = 0;
      removedTombstones.clear();

      const flushPendingDiffs = () => {
        rafHandle = 0;
        if (!pendingDiffs) return;
        const payload = pendingDiffs;
        pendingDiffs = null;

        if (typeof performance !== 'undefined' && performance.mark) {
          performance.mark('fluxa:store-flush:start');
        }

        const state = get();
        // Build a new downloads map, touching ONLY the entries that changed.
        // We use individual object spread per changed item so React (and Zustand
        // shallow equality) can detect which keys flipped — only those DownloadRow
        // instances will re-render.
        let updatedDownloads = state.downloads;
        let changed = false;
        let statusChanged = false;

        for (const diff of payload.diffs) {
          if (removedTombstones.has(diff.id)) {
            continue;
          }
          const current = updatedDownloads[diff.id];
          if (current) {
            // Revision ordering: ignore diffs not newer than the last applied revision.
            if (
              diff.revision !== undefined &&
              current.revision !== undefined &&
              diff.revision <= current.revision
            ) {
              continue;
            }

            if (diff.status !== current.status) {
              statusChanged = true;
            }
            if (!changed) {
              // Copy on first mutation so we don't mutate the existing reference.
              updatedDownloads = { ...updatedDownloads };
              changed = true;
            }
            let safeDownloaded = diff.downloaded;
            const isDownloadingOrPaused =
              (current.status === 'downloading' || current.status === 'paused') &&
              (diff.status === 'downloading' || diff.status === 'paused');
            if (isDownloadingOrPaused && diff.status !== 'failed') {
              safeDownloaded = Math.max(current.downloaded, diff.downloaded);
            } else if (diff.downloaded === 0 && current.downloaded > 0 && diff.status !== 'failed' && diff.status !== 'queued') {
              safeDownloaded = current.downloaded;
            }
            updatedDownloads[diff.id] = {
              ...current,
              downloaded: safeDownloaded,
              size: diff.size !== undefined ? diff.size : current.size,
              speed_bps: diff.speed_bps,
              eta_secs: diff.eta_secs,
              status: diff.status,
              error: diff.error !== undefined ? diff.error : current.error,
              segments: diff.segments,
              revision: diff.revision !== undefined ? diff.revision : current.revision,
              upload_speed_bps: diff.upload_speed_bps ?? current.upload_speed_bps,
              peers: diff.peers ?? current.peers,
            };
          }
        }

        let finalSpeed = payload.global_speed_bps;
        let finalActive = payload.active_count;

        if (statusChanged) {
          const metrics = computeActiveMetrics(updatedDownloads);
          finalActive = metrics.activeCount === 0 ? 0 : payload.active_count;
          finalSpeed = finalActive === 0 ? 0 : payload.global_speed_bps;
        } else if (payload.active_count === 0) {
          finalSpeed = 0;
          finalActive = 0;
        }

        if (changed) {
          useFluxaStore.setState({
            downloads: updatedDownloads,
            globalSpeedBps: finalSpeed,
            activeCount: finalActive,
            ...(statusChanged
              ? {
                  sidebarCounts: computeSidebarCounts(updatedDownloads),
                  startedQueueIds: pruneDrainedStartedQueues(state.startedQueueIds, updatedDownloads),
                }
              : {}),
          });
        } else if (state.globalSpeedBps !== finalSpeed || state.activeCount !== finalActive) {
          useFluxaStore.setState({
            globalSpeedBps: finalSpeed,
            activeCount: finalActive,
          });
        }

        if (typeof performance !== 'undefined' && performance.mark && performance.measure) {
          performance.mark('fluxa:store-flush:end');
          try {
            performance.measure('fluxa:store-flush', 'fluxa:store-flush:start', 'fluxa:store-flush:end');
          } catch {
            // ignore if marks cleared
          }
        }
      };

      const handleCoreEvent = (event: CoreEvent) => {
        const state = get();
        switch (event.event) {
          case 'progress_batch': {
            // Accumulate into the pending slot; coalesce all batches within an animation frame.
            const batch = event.payload as ProgressBatchPayload;
            if (!pendingDiffs) {
              pendingDiffs = { ...batch, diffs: [...batch.diffs] };
            } else {
              const diffMap = new Map<string, ProgressDiff>();
              for (const d of pendingDiffs.diffs) {
                diffMap.set(d.id, d);
              }
              for (const d of batch.diffs) {
                diffMap.set(d.id, d);
              }
              pendingDiffs = {
                timestamp_ms: Math.max(pendingDiffs.timestamp_ms, batch.timestamp_ms),
                global_speed_bps: batch.global_speed_bps,
                active_count: batch.active_count,
                diffs: Array.from(diffMap.values()),
              };
            }
            if (rafHandle === 0) {
              rafHandle = requestAnimationFrame(flushPendingDiffs);
            }
            break;
          }

          case 'download_upserted': {
            const item = event.payload as DownloadItem;
            // Ignore trailing events for removed downloads
            if (removedTombstones.has(item.id)) {
              break;
            }
            const current = state.downloads[item.id];
            // Revision ordering: If download already exists in the store, ignore older revisions.
            // If download is unknown (!current), ALWAYS insert it regardless of revision.
            if (
              current &&
              item.revision !== undefined &&
              current.revision !== undefined &&
              item.revision < current.revision
            ) {
              break;
            }

            if (pendingDiffs) {
              pendingDiffs = {
                ...pendingDiffs,
                diffs: pendingDiffs.diffs.filter((d) => d.id !== item.id),
              };
            }
            let safeDownloaded = item.downloaded;
            if (current) {
              const isDownloadingOrPaused =
                (current.status === 'downloading' || current.status === 'paused') &&
                (item.status === 'downloading' || item.status === 'paused');
              if (isDownloadingOrPaused && item.status !== 'failed') {
                safeDownloaded = Math.max(current.downloaded, item.downloaded);
              } else if (item.downloaded === 0 && current.downloaded > 0 && item.status !== 'failed' && item.status !== 'queued') {
                safeDownloaded = current.downloaded;
              }
            }
            const nextItem = { ...item, downloaded: safeDownloaded };
            const updatedDownloads = { ...state.downloads, [item.id]: nextItem };
            const updatedIds = state.downloadIds.includes(item.id)
              ? state.downloadIds
              : [item.id, ...state.downloadIds];
            const metrics = computeActiveMetrics(updatedDownloads);

            set({
              downloads: updatedDownloads,
              downloadIds: updatedIds,
              globalSpeedBps: metrics.globalSpeedBps,
              activeCount: metrics.activeCount,
              sidebarCounts: computeSidebarCounts(updatedDownloads),
              startedQueueIds: pruneDrainedStartedQueues(state.startedQueueIds, updatedDownloads),
            });
            break;
          }

          case 'download_removed': {
            const { id } = event.payload as { id: DownloadId };
            removedTombstones.add(id);
            setTimeout(() => {
              removedTombstones.delete(id);
            }, 60000);
            if (pendingDiffs) {
              pendingDiffs = {
                ...pendingDiffs,
                diffs: pendingDiffs.diffs.filter((d) => d.id !== id),
              };
            }
            const updatedDownloads = { ...state.downloads };
            delete updatedDownloads[id];
            const updatedIds = state.downloadIds.filter((itemId) => itemId !== id);
            const updatedSelected = state.selectedIds.filter((itemId) => itemId !== id);
            const updatedDrawer = state.activeDrawerId === id ? null : state.activeDrawerId;
            const metrics = computeActiveMetrics(updatedDownloads);

            set({
              downloads: updatedDownloads,
              downloadIds: updatedIds,
              selectedIds: updatedSelected,
              activeDrawerId: updatedDrawer,
              globalSpeedBps: metrics.globalSpeedBps,
              activeCount: metrics.activeCount,
              sidebarCounts: computeSidebarCounts(updatedDownloads),
            });
            break;
          }

          case 'download_completed_toast': {
            const toastPayload = event.payload as {
              id: DownloadId;
              file_name: string;
              dir: string;
              size: number;
              is_image: boolean;
            };
            // Deduplicate by downloadId: never stack identical ones
            if (state.toasts.some((t) => t.downloadId === toastPayload.id)) {
              break;
            }
            const newToast: ToastItem = {
              id: `toast-${toastPayload.id}-${Date.now()}`,
              downloadId: toastPayload.id,
              fileName: toastPayload.file_name,
              dir: toastPayload.dir,
              size: toastPayload.size,
              isImage: toastPayload.is_image,
              createdAt: Date.now(),
            };
            // Max 3 visible
            set({ toasts: [newToast, ...state.toasts.slice(0, 2)] });
            break;
          }

          case 'settings_updated': {
            const newSettings = event.payload as AppSettings;
            applyEffectiveTheme(newSettings.theme);
            set({
              settings: newSettings,
              theme: newSettings.theme,
              compactDensity: newSettings.compact_density,
            });
            break;
          }

          case 'clipboard_url_detected': {
            const { url } = event.payload as { url: string };
            if (!url || state.toasts.some((t) => t.type === 'clipboard' && t.clipboardUrl === url)) {
              break;
            }
            const clipToast: ToastItem = {
              id: `toast-clip-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
              type: 'clipboard',
              title: 'Downloadable link detected',
              message: url,
              clipboardUrl: url,
              createdAt: Date.now(),
            };
            set({ toasts: [clipToast, ...state.toasts.slice(0, 3)] });
            break;
          }

          case 'schedule_countdown_started': {
            const countdownPayload = event.payload as {
              action: FinishScheduleAction;
              seconds_remaining: number;
            };
            set({
              countdownActive: true,
              countdownAction: countdownPayload.action,
              countdownSecondsRemaining: countdownPayload.seconds_remaining,
            });
            break;
          }

          case 'schedule_countdown_cancelled': {
            set({
              countdownActive: false,
              countdownAction: null,
              countdownSecondsRemaining: 0,
            });
            break;
          }

          case 'browser_capture_requested': {
            const req = event.payload as AddDownloadRequest;
            get().openAddDialogWithRequest(req);
            break;
          }

          case 'stats_updated': {
            const stats = event.payload as DailyStats[];
            set({ stats });
            break;
          }

          case 'update_notice': {
            const notice = event.payload as { latest_version: string; release_url: string };
            set({ updateNotice: notice });
            break;
          }

          default:
            break;
        }
      };

      set({ handleCoreEvent });

      // Subscribe to backend core events
      if (unsubscribeCoreEvents) {
        unsubscribeCoreEvents();
        unsubscribeCoreEvents = null;
      }
      unsubscribeCoreEvents = coreClient.subscribe((event: CoreEvent) => {
        get().handleCoreEvent(event);
      });
    } catch (err) {
      console.error('[useFluxaStore] Init error:', err);
    } finally {
      isStoreInitializing = false;
    }
  },

  setActiveFilter: (filter: FilterKind) => set({ activeFilter: filter, selectedIds: [] }),
  setSearchQuery: (query: string) =>
    set((state) => {
      const visibleSet = new Set(
        getFilteredDownloadIds({
          downloadIds: state.downloadIds,
          downloads: state.downloads,
          activeFilter: state.activeFilter,
          searchQuery: query,
        })
      );
      const pruned = state.selectedIds.filter((id) => visibleSet.has(id));
      return {
        searchQuery: query,
        selectedIds: pruned.length === state.selectedIds.length ? state.selectedIds : pruned,
      };
    }),

  selectDownload: (id: DownloadId, multi = false, range = false) => {
    const state = get();
    const { selectedIds } = state;
    if (range && selectedIds.length > 0) {
      const visibleIds = getFilteredDownloadIds(state);
      const lastSelected = selectedIds[selectedIds.length - 1];
      const startIdx = visibleIds.indexOf(lastSelected);
      const endIdx = visibleIds.indexOf(id);
      if (startIdx !== -1 && endIdx !== -1) {
        const [low, high] = startIdx < endIdx ? [startIdx, endIdx] : [endIdx, startIdx];
        const rangeSlice = visibleIds.slice(low, high + 1);
        set({ selectedIds: Array.from(new Set([...selectedIds, ...rangeSlice])) });
        return;
      }
    }

    if (multi) {
      if (selectedIds.includes(id)) {
        set({ selectedIds: selectedIds.filter((itemId) => itemId !== id) });
      } else {
        set({ selectedIds: [...selectedIds, id] });
      }
    } else {
      set({ selectedIds: [id] });
    }
  },

  selectAll: () => set((state) => ({ selectedIds: getFilteredDownloadIds(state) })),
  clearSelection: () => set({ selectedIds: [] }),

  openDrawer: (id: DownloadId) => set({ activeDrawerId: id }),
  closeDrawer: () => set({ activeDrawerId: null }),

  toggleSidebar: () => set((state) => ({ sidebarCollapsed: !state.sidebarCollapsed })),
  setAddDialogOpen: (open: boolean) => set({ addDialogOpen: open }),
  setSettingsOpen: (open: boolean) => set({ settingsOpen: open }),
  setSchedulerOpen: (open: boolean, queueId: string | null = null) =>
    set({ schedulerOpen: open, activeSchedulerQueueId: queueId }),
  setSiteGrabberOpen: (open: boolean) => set({ siteGrabberOpen: open }),
  setStatsOpen: (open: boolean) => set({ statsOpen: open }),

  upsertSchedule: async (schedule: ScheduleConfig, queueId?: string) => {
    const updatedSchedules = await coreClient.dispatch('upsert_schedule', schedule);
    set({ schedules: updatedSchedules });
    if (queueId) {
      const { queues } = get();
      const q = queues.find((item) => item.id === queueId);
      if (q && q.schedule_id !== schedule.id) {
        const updated = { ...q, schedule_id: schedule.id };
        const updatedQueues = await coreClient.dispatch('upsert_queue', updated);
        set({ queues: updatedQueues });
      }
    }
  },

  deleteSchedule: async (id: string) => {
    const updatedSchedules = await coreClient.dispatch('delete_schedule', { id });
    const { queues } = get();
    const updatedQueues = queues.map((q) => (q.schedule_id === id ? { ...q, schedule_id: null } : q));
    set({ schedules: updatedSchedules, queues: updatedQueues });
  },

  cancelCountdown: async () => {
    set({
      countdownActive: false,
      countdownAction: null,
      countdownSecondsRemaining: 0,
    });
    try {
      await coreClient.dispatch('cancel_finish_action_countdown');
    } catch (err) {
      console.error('Failed to cancel finish action countdown:', err);
    }
  },

  triggerFinishAction: async (action: FinishScheduleAction, seconds = 60) => {
    await coreClient.dispatch('trigger_finish_action', { action, countdown_seconds: seconds });
  },

  setTheme: (theme: ThemeMode) => {
    applyEffectiveTheme(theme);
    const nextSettings = { ...get().settings, theme };
    set({ theme, settings: nextSettings });
    coreClient.dispatch('update_settings', nextSettings);
  },

  setCompactDensity: (compactDensity: boolean) => {
    const nextSettings = { ...get().settings, compact_density: compactDensity };
    set({ compactDensity, settings: nextSettings });
    coreClient.dispatch('update_settings', nextSettings);
  },

  syncSavedSettings: (saved: AppSettings) => {
    applyEffectiveTheme(saved.theme);
    set({
      settings: saved,
      theme: saved.theme,
      compactDensity: saved.compact_density,
    });
  },

  dismissUpdateNotice: () => set({ updateNotice: null }),

  dismissToast: (id: string) =>
    set((state) => ({ toasts: state.toasts.filter((t) => t.id !== id) })),

  showErrorToast: (message: string, title?: string) => {
    const newToast: ToastItem = {
      id: `toast-err-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`,
      type: 'error',
      title: title || 'Error',
      message,
      createdAt: Date.now(),
    };
    set((state) => ({ toasts: [newToast, ...state.toasts.slice(0, 4)] }));
  },

  pauseDownload: async (id: DownloadId) => {
    await coreClient.dispatch('pause_download', { id });
  },

  resumeDownload: async (id: DownloadId) => {
    const item = get().downloads[id];
    if (item && item.error && item.error.includes('PARTIAL_FILE_MISSING')) {
      get().openPartialMissingDialog(id, item.file_name);
      return;
    }
    try {
      await coreClient.dispatch('resume_download', { id });
    } catch (err: any) {
      const errStr = err?.message || String(err);
      if (errStr.includes('PARTIAL_FILE_MISSING')) {
        get().openPartialMissingDialog(id, item?.file_name || id);
      } else {
        throw err;
      }
    }
  },

  restartDownload: async (id: DownloadId) => {
    const prevItem = get().downloads[id];
    if (pendingDiffs) {
      pendingDiffs = {
        ...pendingDiffs,
        diffs: pendingDiffs.diffs.filter((d) => d.id !== id),
      };
    }
    set((state) => {
      const cur = state.downloads[id];
      if (!cur) return state;
      return {
        downloads: {
          ...state.downloads,
          [id]: {
            ...cur,
            downloaded: 0,
            status: 'queued',
            error: null,
            speed_bps: 0,
            eta_secs: null,
            segments: [],
          },
        },
      };
    });
    try {
      await coreClient.dispatch('restart_download', { id });
    } catch (err) {
      console.error('Failed to restart download:', err);
      if (prevItem) {
        set((state) => ({
          downloads: { ...state.downloads, [id]: prevItem },
        }));
      }
      const raw = err instanceof Error ? err.message : String(err);
      get().showErrorToast(formatErrorMessage(raw) || raw, 'Restart Failed');
    }
  },

  cancelDownload: async (id: DownloadId, deleteFile = true) => {
    await coreClient.dispatch('cancel_download', { id, delete_partial_file: deleteFile });
  },

  deleteDownload: async (id: DownloadId, deleteDisk = false) => {
    const state = get();
    const prevItem = state.downloads[id];
    const prevIndex = state.downloadIds.indexOf(id);
    const prevSelected = state.selectedIds;
    const prevDrawer = state.activeDrawerId;

    removedTombstones.add(id);
    const tombstoneTimer = setTimeout(() => {
      removedTombstones.delete(id);
    }, 60000);
    if (pendingDiffs) {
      pendingDiffs = {
        ...pendingDiffs,
        diffs: pendingDiffs.diffs.filter((d) => d.id !== id),
      };
    }
    const updatedDownloads = { ...state.downloads };
    delete updatedDownloads[id];
    const updatedIds = state.downloadIds.filter((itemId) => itemId !== id);
    const updatedSelected = state.selectedIds.filter((itemId) => itemId !== id);
    const updatedDrawer = state.activeDrawerId === id ? null : state.activeDrawerId;
    const metrics = computeActiveMetrics(updatedDownloads);

    set({
      downloads: updatedDownloads,
      downloadIds: updatedIds,
      selectedIds: updatedSelected,
      activeDrawerId: updatedDrawer,
      globalSpeedBps: metrics.globalSpeedBps,
      activeCount: metrics.activeCount,
      sidebarCounts: computeSidebarCounts(updatedDownloads),
    });

    try {
      await coreClient.dispatch('delete_download', { id, delete_file_on_disk: deleteDisk });
    } catch (err) {
      clearTimeout(tombstoneTimer);
      removedTombstones.delete(id);
      console.error('[useFluxaStore] deleteDownload error:', err);
      if (prevItem) {
        set((cur) => {
          const restoredDownloads = { ...cur.downloads, [id]: prevItem };
          const restoredIds = [...cur.downloadIds];
          if (!restoredIds.includes(id)) {
            restoredIds.splice(prevIndex >= 0 ? Math.min(prevIndex, restoredIds.length) : 0, 0, id);
          }
          const restoredMetrics = computeActiveMetrics(restoredDownloads);
          return {
            downloads: restoredDownloads,
            downloadIds: restoredIds,
            selectedIds: prevSelected,
            activeDrawerId: prevDrawer,
            globalSpeedBps: restoredMetrics.globalSpeedBps,
            activeCount: restoredMetrics.activeCount,
            sidebarCounts: computeSidebarCounts(restoredDownloads),
          };
        });
      }
      const raw = err instanceof Error ? err.message : String(err);
      get().showErrorToast(formatErrorMessage(raw) || raw, 'Delete Failed');
    }
  },

  retryDownload: async (id: DownloadId) => {
    try {
      await coreClient.dispatch('retry_download', { id });
    } catch (err) {
      const raw = err instanceof Error ? err.message : String(err);
      get().showErrorToast(formatErrorMessage(raw) || raw, 'Retry Failed');
    }
  },

  resolveConflict: async (id: DownloadId, policy: ConflictPolicy) => {
    try {
      await coreClient.dispatch('resolve_conflict', { id, policy });
    } catch (err) {
      const raw = err instanceof Error ? err.message : String(err);
      get().showErrorToast(formatErrorMessage(raw) || raw, 'Conflict Resolution Failed');
    }
  },

  resolveRemoteChanged: async (id: DownloadId, restartFromScratch: boolean) => {
    try {
      await coreClient.dispatch('resolve_remote_changed_decision', {
        id,
        restart_from_scratch: restartFromScratch,
      });
    } catch (err) {
      const raw = err instanceof Error ? err.message : String(err);
      get().showErrorToast(formatErrorMessage(raw) || raw, 'Resume Decision Failed');
    }
  },

  refreshExpiredLink: async (id: DownloadId, newUrl: string) => {
    try {
      await coreClient.dispatch('refresh_expired_link', {
        id,
        new_url: newUrl.trim(),
        headers: {},
      });
    } catch (err) {
      const raw = err instanceof Error ? err.message : String(err);
      get().showErrorToast(formatErrorMessage(raw) || raw, 'Refresh Link Failed');
      throw err;
    }
  },

  pauseAll: async () => {
    await coreClient.dispatch('pause_all');
  },

  resumeAll: async () => {
    await coreClient.dispatch('resume_all');
  },

  toggleSpeedLimiter: async () => {
    const { settings } = get();
    const newEnabled = !settings.speed_limiter_enabled;
    // Preserve configured global_speed_limit_bps when toggling limiter off/on
    const configuredLimit = settings.global_speed_limit_bps || (newEnabled ? 10_000_000 : null);
    await coreClient.dispatch('set_global_speed_limit', {
      enabled: newEnabled,
      limit_bps: configuredLimit,
    });
  },

  createQueue: async (name: string, maxParallel = 4) => {
    const id = `q-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 6)}`;
    const newQueue: QueueConfig = {
      id,
      name,
      max_parallel: maxParallel,
      schedule_id: null,
      speed_limit_bps: null,
    };
    const updatedQueues = await coreClient.dispatch('upsert_queue', newQueue);
    set({ queues: updatedQueues });
    return newQueue;
  },

  renameQueue: async (id: string, name: string) => {
    const { queues } = get();
    const existing = queues.find((q) => q.id === id);
    if (!existing) return;
    const updated: QueueConfig = { ...existing, name };
    const updatedQueues = await coreClient.dispatch('upsert_queue', updated);
    set({ queues: updatedQueues });
  },

  deleteQueue: async (id: string) => {
    if (id === 'main') return;
    const updatedQueues = await coreClient.dispatch('delete_queue', { id });
    const { downloads, activeFilter } = get();
    const nextDownloads: Record<DownloadId, DownloadItem> = {};
    for (const [dId, item] of Object.entries(downloads)) {
      if (item.queue_id === id) {
        nextDownloads[dId] = { ...item, queue_id: 'main' };
      } else {
        nextDownloads[dId] = item;
      }
    }
    const nextFilter: FilterKind =
      activeFilter.type === 'queue' && activeFilter.queueId === id
        ? { type: 'queue', queueId: 'main' }
        : activeFilter;

    set({
      queues: updatedQueues,
      downloads: nextDownloads,
      activeFilter: nextFilter,
      sidebarCounts: computeSidebarCounts(nextDownloads),
    });
  },

  updateQueueMaxParallel: async (id: string, maxParallel: number) => {
    const clamped = Math.max(1, Math.min(16, maxParallel));
    const { queues } = get();
    const existing = queues.find((q) => q.id === id);
    if (!existing) return;
    const updated: QueueConfig = { ...existing, max_parallel: clamped };
    const updatedQueues = await coreClient.dispatch('upsert_queue', updated);
    set({ queues: updatedQueues });
  },

  startQueue: async (id: string) => {
    set((s) => ({ startedQueueIds: { ...s.startedQueueIds, [id]: true } }));
    await coreClient.dispatch('start_queue', { queue_id: id });
  },

  stopQueue: async (id: string) => {
    set((s) => ({ startedQueueIds: { ...s.startedQueueIds, [id]: false } }));
    await coreClient.dispatch('stop_queue', { queue_id: id });
  },

  moveDownloadToQueue: async (downloadId: DownloadId, targetQueueId: string) => {
    await coreClient.dispatch('move_download_to_queue', { id: downloadId, queue_id: targetQueueId });
    const { downloads } = get();
    const item = downloads[downloadId];
    if (item) {
      const updatedDownloads = {
        ...downloads,
        [downloadId]: { ...item, queue_id: targetQueueId },
      };
      set({
        downloads: updatedDownloads,
        sidebarCounts: computeSidebarCounts(updatedDownloads),
      });
    }
  },

  reorderQueue: async (queueId: string, orderedIds: DownloadId[]) => {
    await coreClient.dispatch('reorder_queue', {
      queue_id: queueId,
      ordered_download_ids: orderedIds,
    });
    set((state) => {
      const queueSet = new Set(orderedIds);
      const remainingIds = state.downloadIds.filter((id) => !queueSet.has(id));
      return {
        downloadIds: [...orderedIds, ...remainingIds],
      };
    });
  },
}));

if (typeof window !== 'undefined' && (import.meta.env.MODE === 'test' || import.meta.env.VITE_PREVIEW === 'true')) {
  (window as any).__fluxaStore = useFluxaStore;
  (window as any).__fluxaCoreClient = coreClient;
}
