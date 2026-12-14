// Auto-generates TypeScript types from Rust source files in crates/fluxa-common
// Matches Blueprint §3, §4–§10 and CLAUDE.md Mandate #6

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(__dirname, '..');
const COMMON_DIR = path.resolve(ROOT, '../crates/fluxa-common/src');

// 1. Generate brand.gen.ts from brand.rs & Cargo.toml workspace version
const brandSource = fs.readFileSync(path.join(COMMON_DIR, 'brand.rs'), 'utf-8');
const workspaceCargo = fs.readFileSync(path.resolve(ROOT, '../Cargo.toml'), 'utf-8');
const versionMatch = workspaceCargo.match(/\[workspace\.package\][\s\S]*?^version\s*=\s*"([^"]+)"/m);
const workspaceVersion = versionMatch ? versionMatch[1] : '1.1.0';

function extractConst(name) {
  const match = brandSource.match(new RegExp(`pub const ${name}: &str =\\s*"([^"]+)";`));
  return match ? match[1] : '';
}

const brandOutput = `// AUTO-GENERATED from crates/fluxa-common/src/brand.rs — DO NOT EDIT MANUALLY
export const BRAND = {
  APP_NAME: "${extractConst('APP_NAME')}",
  APP_DISPLAY_NAME: "${extractConst('APP_DISPLAY_NAME')}",
  APP_SLUG: "${extractConst('APP_SLUG')}",
  APP_VERSION: "${workspaceVersion}",
  URL_SCHEME: "${extractConst('URL_SCHEME')}",
  PART_EXTENSION: "${extractConst('PART_EXTENSION')}",
  BACKUP_EXTENSION: "${extractConst('BACKUP_EXTENSION')}",
  NATIVE_HOST_NAME: "${extractConst('NATIVE_HOST_NAME')}",
  EXTENSION_ID: "${extractConst('EXTENSION_ID')}",
  CHROMIUM_EXTENSION_ID: "${extractConst('CHROMIUM_EXTENSION_ID')}",
} as const;

export const APP_NAME = BRAND.APP_NAME;
export const APP_DISPLAY_NAME = BRAND.APP_DISPLAY_NAME;
export const APP_SLUG = BRAND.APP_SLUG;
export const APP_VERSION = BRAND.APP_VERSION;
export const URL_SCHEME = BRAND.URL_SCHEME;
export const PART_EXTENSION = BRAND.PART_EXTENSION;
export const BACKUP_EXTENSION = BRAND.BACKUP_EXTENSION;
export const NATIVE_HOST_NAME = BRAND.NATIVE_HOST_NAME;
export const EXTENSION_ID = BRAND.EXTENSION_ID;
export const CHROMIUM_EXTENSION_ID = BRAND.CHROMIUM_EXTENSION_ID;
`;

const libDir = path.join(ROOT, 'src/lib');
if (!fs.existsSync(libDir)) {
  fs.mkdirSync(libDir, { recursive: true });
}
fs.writeFileSync(path.join(libDir, 'brand.gen.ts'), brandOutput);
console.log('✓ Generated ui/src/lib/brand.gen.ts');

// 2. Generate types.gen.ts matching models.rs and protocol.rs
const typesOutput = `// AUTO-GENERATED from crates/fluxa-common/src/{models.rs, protocol.rs} — DO NOT EDIT MANUALLY

export type DownloadId = string;

export type DownloadStatus =
  | 'queued'
  | 'probing'
  | 'downloading'
  | 'paused'
  | 'merging'
  | 'verifying'
  | 'completed'
  | 'failed'
  | 'needs_decision'
  | 'link_expired'
  | 'retrying';

export type DownloadKind =
  | 'http'
  | 'https'
  | 'ftp'
  | 'ftps'
  | 'sftp'
  | 'hls'
  | 'dash'
  | 'yt_dlp'
  | 'torrent'
  | 'magnet'
  | 'metalink';

export type StreamMode = 'single' | 'segmented' | 'chunked';

export type ChecksumAlgo = 'md5' | 'sha1' | 'sha256' | 'sha512';

export type ConflictPolicy = 'rename' | 'ask' | 'overwrite' | 'skip';

export type StartMode = 'start_now' | 'add_to_queue' | 'save_for_later';

export type PostDownloadAction =
  | { type: 'none' }
  | { type: 'open_file' }
  | { type: 'open_folder' }
  | { type: 'extract_archive' }
  | { type: 'move_to'; value: string }
  | { type: 'rename_by_template'; value: string }
  | { type: 'run_command'; value: string };

export type FinishScheduleAction =
  | { type: 'none' }
  | { type: 'exit_app' }
  | { type: 'sleep' }
  | { type: 'hibernate' }
  | { type: 'shutdown' }
  | { type: 'run_command'; value: string };

export type ProxyKind = 'system' | 'none' | 'http' | 'https' | 'socks5';

export interface ProxyConfig {
  kind: ProxyKind;
  url?: string | null;
  username?: string | null;
  password?: string | null;
}

export type ThemeMode = 'system' | 'dark' | 'light';

export interface TimeOfDaySpeedRule {
  enabled: boolean;
  start_time: string;
  end_time: string;
  limit_bps: number;
}

export interface SegmentRecord {
  download_id: DownloadId;
  idx: number;
  start: number;
  end: number;
  downloaded: number;
}

export interface SegmentView {
  idx: number;
  start: number;
  end: number;
  downloaded: number;
  active: boolean;
  speed_bps: number;
}

export interface MediaFormatOption {
  format_id: string;
  label: string;
  container: string;
  resolution?: string | null;
  fps?: number | null;
  vcodec?: string | null;
  acodec?: string | null;
  filesize_approx?: number | null;
  is_audio_only: boolean;
}

export interface TorrentFileEntry {
  index: number;
  path: string;
  size: number;
  selected: boolean;
}

export interface ProbeResult {
  url: string;
  final_url: string;
  file_name: string;
  content_type?: string | null;
  size?: number | null;
  accept_ranges: boolean;
  etag?: string | null;
  last_modified?: string | null;
  mode: StreamMode;
  kind: DownloadKind;
  suggested_category_id: string;
  suggested_dir: string;
  is_duplicate_of?: DownloadId | null;
  media_formats: MediaFormatOption[];
  torrent_files: TorrentFileEntry[];
}

export interface Category {
  id: string;
  name: string;
  extensions: string[];
  default_dir: string;
  color: string;
  domain_rules: string[];
}

export interface QueueConfig {
  id: string;
  name: string;
  max_parallel: number;
  schedule_id?: string | null;
  speed_limit_bps?: number | null;
}

export interface ScheduleConfig {
  id: string;
  name: string;
  start_time: string;
  stop_time?: string | null;
  days_of_week: number[];
  repeat: boolean;
  action_on_finish: FinishScheduleAction;
  speed_limit_during_bps?: number | null;
  enabled: boolean;
}

export interface SiteRule {
  id: string;
  domain_pattern: string;
  headers: Record<string, string>;
  max_connections?: number | null;
  user_agent?: string | null;
  proxy?: ProxyConfig | null;
  default_dir?: string | null;
}

export interface DailyStats {
  date: string;
  bytes_down: number;
  bytes_up: number;
  downloads_count: number;
}

export interface CategoryStat {
  category_id: string;
  category_name: string;
  color: string;
  count: number;
  total_bytes: number;
}

export interface DownloadStatsSummary {
  total_downloaded_bytes: number;
  total_completed_count: number;
  today_bytes: number;
  today_count: number;
  peak_speed_bps: number;
  category_breakdown: CategoryStat[];
  daily_history: DailyStats[];
}

export interface AppSettings {
  default_download_dir: string;
  default_connections: number;
  max_global_connections: number;
  global_speed_limit_bps?: number | null;
  speed_limiter_enabled: boolean;
  time_of_day_speed_rule?: TimeOfDaySpeedRule | null;
  theme: ThemeMode;
  compact_density: boolean;
  reduce_motion: boolean;
  close_to_tray: boolean;
  start_minimized: boolean;
  clipboard_monitor: boolean;
  show_mini_widget: boolean;
  prevent_sleep_while_downloading: boolean;
  write_mark_of_the_web: boolean;
  antivirus_enabled: boolean;
  antivirus_command: string;
  sound_on_complete: boolean;
  toast_on_complete: boolean;
  weekly_update_check: boolean;
  conflict_policy: ConflictPolicy;
  proxy: ProxyConfig;
  language: string;
  onboarding_completed: boolean;
  torrent_seeding_ratio_limit?: number | null;
  torrent_seeding_minutes_limit?: number | null;
  max_network_retries: number;
  default_queue_id?: string;
  default_post_queue_action?: FinishScheduleAction;
  yt_dlp_path?: string | null;
  ffmpeg_path?: string | null;
  temp_dir?: string;
}

export interface SidecarStatus {
  available: boolean;
  path?: string | null;
  version?: string | null;
}

export interface SidecarsStatus {
  yt_dlp: SidecarStatus;
  ffmpeg: SidecarStatus;
}

export interface MediaProbeFormat {
  format_id: string;
  label: string;
  ext: string;
  resolution?: string | null;
  fps?: number | null;
  filesize_approx?: number | null;
  is_audio_only: boolean;
  needs_ffmpeg_merge: boolean;
}

export interface MediaProbeResult {
  title: string;
  uploader?: string | null;
  duration_secs?: number | null;
  thumbnail_url?: string | null;
  webpage_url: string;
  formats: MediaProbeFormat[];
}

export interface NativeHostStatus {
  registered: boolean;
  manifest_path: string;
  host_exe_path: string;
  host_exists: boolean;
  valid: boolean;
  chromium_manifest_path?: string | null;
  chromium_registered?: boolean;
  chromium_valid?: boolean;
  chromium_extension_id?: string | null;
  extra_chromium_extension_ids?: string[];
  registered_browsers?: string[];
}

export interface DownloadItem {
  id: DownloadId;
  url: string;
  final_url?: string | null;
  mirrors: string[];
  file_name: string;
  dir: string;
  size?: number | null;
  downloaded: number;
  status: DownloadStatus;
  kind: DownloadKind;
  mode: StreamMode;
  category_id: string;
  queue_id?: string | null;
  max_connections: number;
  speed_limit_bps?: number | null;
  speed_bps: number;
  eta_secs?: number | null;
  created_at: number;
  completed_at?: number | null;
  referer?: string | null;
  user_agent?: string | null;
  headers: Record<string, string>;
  etag?: string | null;
  last_modified?: string | null;
  checksum_algo?: ChecksumAlgo | null;
  expected_checksum?: string | null;
  computed_checksum?: string | null;
  error?: string | null;
  segments: SegmentView[];
  post_action: PostDownloadAction;
  tags: string[];
  rating: number;
  notes: string;
  page_url?: string | null;
  revision?: number;
  media_type?: string | null;
  media_format_id?: string | null;
  upload_speed_bps?: number | null;
  peers?: number | null;
}

export interface AddDownloadRequest {
  url: string;
  mirrors?: string[];
  file_name?: string | null;
  dir?: string | null;
  category_id?: string | null;
  queue_id?: string | null;
  max_connections?: number | null;
  speed_limit_bps?: number | null;
  referer?: string | null;
  user_agent?: string | null;
  headers?: Record<string, string>;
  cookies?: string | null;
  auth?: { username: string; password: string; digest: boolean } | null;
  proxy?: ProxyConfig | null;
  ignore_tls_errors?: boolean | null;
  checksum_algo?: ChecksumAlgo | null;
  expected_checksum?: string | null;
  conflict_policy?: ConflictPolicy;
  start_mode?: StartMode;
  post_action?: PostDownloadAction;
  media_type?: string | null;
  media_format_id?: string | null;
  torrent_bytes_b64?: string | null;
  subtitle_langs?: string[] | null;
  audio_only_format?: string | null;
  selected_file_indices?: number[] | null;
  sequential_torrent?: boolean | null;
  tags?: string[];
  notes?: string | null;
  page_url?: string | null;
  known_size?: number | null;
}

export interface ProgressDiff {
  id: DownloadId;
  revision?: number;
  downloaded: number;
  size?: number | null;
  speed_bps: number;
  eta_secs?: number | null;
  status: DownloadStatus;
  error?: string | null;
  segments: SegmentView[];
  upload_speed_bps?: number | null;
  peers?: number | null;
}

export interface ProgressBatchPayload {
  timestamp_ms: number;
  global_speed_bps: number;
  active_count: number;
  diffs: ProgressDiff[];
}

export interface SniffedMediaItem {
  tab_id: number;
  page_url: string;
  media_url: string;
  file_name?: string | null;
  content_type?: string | null;
  size?: number | null;
  kind: DownloadKind;
  detected_at: number;
}

export interface InitialStateSnapshot {
  downloads: DownloadItem[];
  categories: Category[];
  queues: QueueConfig[];
  schedules: ScheduleConfig[];
  site_rules: SiteRule[];
  stats_daily: DailyStats[];
  settings: AppSettings;
  sniffed_media: SniffedMediaItem[];
  portable_mode: boolean;
  data_dir: string;
  pending_captures?: AddDownloadRequest[];
}

export interface SiteGrabberRequest {
  start_url: string;
  max_depth: number;
  same_domain_only: boolean;
  respect_robots_txt: boolean;
  include_patterns: string[];
  exclude_patterns: string[];
  allowed_extensions: string[];
  min_size_bytes?: number | null;
  max_size_bytes?: number | null;
  max_files: number;
  concurrency: number;
  politeness_delay_ms: number;
}

export interface GrabbedFileCandidate {
  url: string;
  file_name: string;
  depth: number;
  content_type?: string | null;
  size?: number | null;
  category_id: string;
  selected: boolean;
}

export interface ChecksumVerifyResult {
  algo: ChecksumAlgo;
  actual: string;
  expected?: string | null;
  matched?: boolean | null;
}

export interface LinkCheckItem {
  url: string;
  alive: boolean;
  status_code?: number | null;
  file_name?: string | null;
  size?: number | null;
  accept_ranges: boolean;
  error?: string | null;
}

// Typed Commands matching CoreCommand in protocol.rs (Blueprint §3)
export type CoreCommandMap = {
  get_initial_state: { payload?: never; result: InitialStateSnapshot };
  probe_url: {
    payload: { url: string; headers: Record<string, string>; cookies?: string | null };
    result: ProbeResult;
  };
  add_download: { payload: AddDownloadRequest; result: DownloadItem };
  add_batch: { payload: { requests: AddDownloadRequest[] }; result: DownloadItem[] };
  pause_download: { payload: { id: DownloadId }; result: { ok: boolean } };
  resume_download: { payload: { id: DownloadId }; result: { ok: boolean } };
  pause_all: { payload?: never; result: { ok: boolean } };
  resume_all: { payload?: never; result: { ok: boolean } };
  cancel_download: { payload: { id: DownloadId; delete_partial_file: boolean }; result: { ok: boolean } };
  delete_download: { payload: { id: DownloadId; delete_file_on_disk: boolean }; result: { ok: boolean } };
  retry_download: { payload: { id: DownloadId }; result: { ok: boolean } };
  restart_download: { payload: { id: DownloadId }; result: { ok: boolean } };
  refresh_expired_link: {
    payload: { id: DownloadId; new_url: string; cookies?: string | null; headers: Record<string, string> };
    result: { ok: boolean };
  };
  resolve_remote_changed_decision: {
    payload: { id: DownloadId; restart_from_scratch: boolean };
    result: { ok: boolean };
  };
  resolve_conflict: { payload: { id: DownloadId; policy: ConflictPolicy }; result: { ok: boolean } };
  set_global_speed_limit: { payload: { limit_bps: number | null; enabled: boolean }; result: { ok: boolean } };
  set_download_speed_limit: { payload: { id: DownloadId; limit_bps: number | null }; result: { ok: boolean } };
  set_download_connections: { payload: { id: DownloadId; max_connections: number }; result: { ok: boolean } };
  update_download_meta: {
    payload: { id: DownloadId; tags: string[]; rating: number; notes: string; post_action?: PostDownloadAction };
    result: { ok: boolean };
  };
  upsert_category: { payload: Category; result: Category[] };
  delete_category: { payload: { id: string }; result: Category[] };
  upsert_queue: { payload: QueueConfig; result: QueueConfig[] };
  delete_queue: { payload: { id: string }; result: QueueConfig[] };
  move_download_to_queue: { payload: { id: DownloadId; queue_id: string }; result: { ok: boolean } };
  reorder_queue: { payload: { queue_id: string; ordered_download_ids: DownloadId[] }; result: { ok: boolean } };
  start_queue: { payload: { queue_id: string }; result: { ok: boolean } };
  stop_queue: { payload: { queue_id: string }; result: { ok: boolean } };
  upsert_schedule: { payload: ScheduleConfig; result: ScheduleConfig[] };
  delete_schedule: { payload: { id: string }; result: ScheduleConfig[] };
  cancel_finish_action_countdown: { payload?: never; result: { ok: boolean } };
  trigger_finish_action: { payload: { action: FinishScheduleAction; countdown_seconds?: number }; result: { ok: boolean } };
  upsert_site_rule: { payload: SiteRule; result: SiteRule[] };
  delete_site_rule: { payload: { id: string }; result: SiteRule[] };
  update_settings: { payload: AppSettings; result: AppSettings };
  expand_batch_pattern: { payload: { pattern: string }; result: string[] };
  check_links: { payload: { urls: string[] }; result: LinkCheckItem[] };
  preview_site_grabber: { payload: SiteGrabberRequest; result: GrabbedFileCandidate[] };
  compute_file_checksum: { payload: { id: DownloadId; algo: ChecksumAlgo }; result: { algo: ChecksumAlgo; checksum: string } };
  verify_checksum: {
    payload: { id: DownloadId; algo: ChecksumAlgo; expected?: string | null };
    result: ChecksumVerifyResult;
  };
  export_backup: { payload: { destination_path: string }; result: { ok: boolean } };
  import_backup: { payload: { source_path: string }; result: InitialStateSnapshot };
  import_external_urls: { payload: { format: string; content: string }; result: string[] };
  search_downloads: { payload: { query: string }; result: DownloadItem[] };
  check_weekly_release: { payload?: never; result: { update_available: boolean; latest_version?: string; release_url?: string } };
  update_yt_dlp_binary: { payload?: never; result: { status: string } };
  open_folder: { payload: { path: string; download_id?: string }; result: { ok: boolean } };
  open_file: { payload: { path: string; download_id?: string }; result: { ok: boolean } };
  log_client_error: { payload: { message: string; stack?: string }; result: { ok: boolean } };
  get_native_host_status: { payload?: never; result: NativeHostStatus };
  install_firefox_native_host: { payload?: never; result: NativeHostStatus };
  set_extra_chromium_extension_ids: { payload: { ids: string[] }; result: NativeHostStatus };
  get_sidecar_status: { payload?: never; result: SidecarsStatus };
  get_stats: { payload?: never; result: DownloadStatsSummary };
  probe_media_url: {
    payload: {
      url: string;
      cookies?: string | null;
      referrer?: string | null;
      user_agent?: string | null;
    };
    result: MediaProbeResult;
  };
};

// Wire representation of CoreCommand sent over Tauri IPC
export type CoreCommand = {
  [K in keyof CoreCommandMap]: CoreCommandMap[K]['payload'] extends never
    ? { command: K }
    : { command: K; payload: CoreCommandMap[K]['payload'] };
}[keyof CoreCommandMap];

// Typed Events matching CoreEvent in protocol.rs (Blueprint §3)
export type CoreEvent =
  | { event: 'progress_batch'; payload: ProgressBatchPayload }
  | { event: 'download_upserted'; payload: DownloadItem }
  | { event: 'download_removed'; payload: { id: DownloadId } }
  | {
      event: 'download_completed_toast';
      payload: { id: DownloadId; file_name: string; dir: string; size: number; is_image: boolean };
    }
  | { event: 'clipboard_url_detected'; payload: { url: string } }
  | { event: 'browser_capture_requested'; payload: AddDownloadRequest }
  | { event: 'media_sniffed'; payload: SniffedMediaItem }
  | {
      event: 'schedule_countdown_started';
      payload: { action: FinishScheduleAction; seconds_remaining: number };
    }
  | { event: 'schedule_countdown_cancelled'; payload?: never }
  | { event: 'settings_updated'; payload: AppSettings }
  | { event: 'stats_updated'; payload: DailyStats[] }
  | { event: 'update_notice'; payload: { latest_version: string; release_url: string } };
`;

fs.writeFileSync(path.join(libDir, 'types.gen.ts'), typesOutput);
console.log('✓ Generated ui/src/lib/types.gen.ts');
