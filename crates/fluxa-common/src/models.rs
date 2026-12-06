//! Shared domain models, database DTOs, and configuration structures.
//! Matches Blueprint §4–§10.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

pub type DownloadId = String;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadStatus {
    Queued,
    Probing,
    Downloading,
    Paused,
    Merging,
    Verifying,
    Completed,
    Failed,
    /// Server ETag / Last-Modified changed on resume; user chooses Restart or Keep.
    NeedsDecision,
    /// Server returned 403/410 mid-download; user can refresh link from browser.
    LinkExpired,
    /// Transient network error encountered; auto-retrying with exponential backoff.
    Retrying,
}

impl DownloadStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Probing => "probing",
            Self::Downloading => "downloading",
            Self::Paused => "paused",
            Self::Merging => "merging",
            Self::Verifying => "verifying",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::NeedsDecision => "needs_decision",
            Self::LinkExpired => "link_expired",
            Self::Retrying => "retrying",
        }
    }

    pub fn from_db(s: &str) -> Self {
        match s {
            "queued" => Self::Queued,
            "probing" => Self::Probing,
            "downloading" => Self::Downloading,
            "paused" => Self::Paused,
            "merging" => Self::Merging,
            "verifying" => Self::Verifying,
            "completed" => Self::Completed,
            "failed" => Self::Failed,
            "needs_decision" => Self::NeedsDecision,
            "link_expired" => Self::LinkExpired,
            "retrying" => Self::Retrying,
            _ => Self::Paused,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadKind {
    Http,
    Https,
    Ftp,
    Ftps,
    Sftp,
    Hls,
    Dash,
    YtDlp,
    Torrent,
    Magnet,
    Metalink,
}

impl DownloadKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Https => "https",
            Self::Ftp => "ftp",
            Self::Ftps => "ftps",
            Self::Sftp => "sftp",
            Self::Hls => "hls",
            Self::Dash => "dash",
            Self::YtDlp => "ytdlp",
            Self::Torrent => "torrent",
            Self::Magnet => "magnet",
            Self::Metalink => "metalink",
        }
    }

    pub fn from_db(s: &str) -> Self {
        match s {
            "http" => Self::Http,
            "https" => Self::Https,
            "ftp" => Self::Ftp,
            "ftps" => Self::Ftps,
            "sftp" => Self::Sftp,
            "hls" => Self::Hls,
            "dash" => Self::Dash,
            "ytdlp" => Self::YtDlp,
            "torrent" => Self::Torrent,
            "magnet" => Self::Magnet,
            "metalink" => Self::Metalink,
            _ => Self::Https,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StreamMode {
    /// Server supports byte ranges and content length is known.
    Segmented,
    /// Server does not support byte ranges, but content length is known.
    Single,
    /// Content length is unknown (chunked transfer).
    Chunked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChecksumAlgo {
    Md5,
    Sha1,
    Sha256,
    Sha512,
}

impl ChecksumAlgo {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Md5 => "md5",
            Self::Sha1 => "sha1",
            Self::Sha256 => "sha256",
            Self::Sha512 => "sha512",
        }
    }

    pub fn from_db(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "md5" => Some(Self::Md5),
            "sha1" | "sha-1" => Some(Self::Sha1),
            "sha256" | "sha-256" => Some(Self::Sha256),
            "sha512" | "sha-512" => Some(Self::Sha512),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ConflictPolicy {
    #[default]
    Rename,
    Ask,
    Overwrite,
    Skip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum StartMode {
    #[default]
    StartNow,
    AddToQueue,
    SaveForLater,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum PostDownloadAction {
    #[default]
    None,
    OpenFile,
    OpenFolder,
    ExtractArchive,
    MoveTo(String),
    RenameByTemplate(String),
    RunCommand(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum FinishScheduleAction {
    #[default]
    None,
    ExitApp,
    Sleep,
    Hibernate,
    Shutdown,
    RunCommand(String),
}

/// Byte range segment [start..=end] (inclusive bounds, matching HTTP Range header).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SegmentRecord {
    pub download_id: DownloadId,
    pub idx: u32,
    pub start: u64,
    /// Inclusive end byte offset.
    pub end: u64,
    pub downloaded: u64,
}

impl SegmentRecord {
    pub fn total_len(&self) -> u64 {
        if self.end >= self.start {
            self.end - self.start + 1
        } else {
            0
        }
    }

    pub fn remaining(&self) -> u64 {
        self.total_len().saturating_sub(self.downloaded)
    }

    pub fn next_offset(&self) -> u64 {
        self.start.saturating_add(self.downloaded)
    }

    pub fn is_complete(&self) -> bool {
        self.downloaded >= self.total_len()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SegmentView {
    pub idx: u32,
    pub start: u64,
    pub end: u64,
    pub downloaded: u64,
    pub active: bool,
    pub speed_bps: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthCredentials {
    pub username: String,
    pub password: String,
    pub digest: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProxyKind {
    System,
    None,
    Http,
    Https,
    Socks5,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxyConfig {
    pub kind: ProxyKind,
    pub url: Option<String>,
    pub username: Option<String>,
    pub password: Option<String>,
}

impl ProxyConfig {
    pub fn none() -> Self {
        Self {
            kind: ProxyKind::None,
            url: None,
            username: None,
            password: None,
        }
    }
}

impl Default for ProxyConfig {
    fn default() -> Self {
        Self {
            kind: ProxyKind::System,
            url: None,
            username: None,
            password: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadItem {
    pub id: DownloadId,
    pub url: String,
    pub final_url: Option<String>,
    pub mirrors: Vec<String>,
    pub file_name: String,
    pub dir: String,
    pub size: Option<u64>,
    pub downloaded: u64,
    pub status: DownloadStatus,
    pub kind: DownloadKind,
    pub mode: StreamMode,
    pub category_id: String,
    pub queue_id: Option<String>,
    pub max_connections: u8,
    pub speed_limit_bps: Option<u64>,
    pub speed_bps: u64,
    pub eta_secs: Option<u64>,
    pub created_at: i64,
    pub completed_at: Option<i64>,
    pub referer: Option<String>,
    pub user_agent: Option<String>,
    pub headers: BTreeMap<String, String>,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub checksum_algo: Option<ChecksumAlgo>,
    pub expected_checksum: Option<String>,
    pub computed_checksum: Option<String>,
    pub error: Option<String>,
    pub segments: Vec<SegmentView>,
    pub post_action: PostDownloadAction,
    pub tags: Vec<String>,
    pub rating: u8,
    pub notes: String,
    pub page_url: Option<String>,
    #[serde(default)]
    pub revision: u64,
    #[serde(default)]
    pub media_type: Option<String>,
    #[serde(default)]
    pub media_format_id: Option<String>,
    #[serde(default)]
    pub upload_speed_bps: Option<u64>,
    #[serde(default)]
    pub peers: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddDownloadRequest {
    pub url: String,
    #[serde(default)]
    pub mirrors: Vec<String>,
    pub file_name: Option<String>,
    pub dir: Option<String>,
    pub category_id: Option<String>,
    pub queue_id: Option<String>,
    pub max_connections: Option<u8>,
    pub speed_limit_bps: Option<u64>,
    pub referer: Option<String>,
    pub user_agent: Option<String>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    pub cookies: Option<String>,
    pub auth: Option<AuthCredentials>,
    pub proxy: Option<ProxyConfig>,
    pub ignore_tls_errors: Option<bool>,
    pub checksum_algo: Option<ChecksumAlgo>,
    pub expected_checksum: Option<String>,
    #[serde(default)]
    pub conflict_policy: Option<ConflictPolicy>,
    #[serde(default)]
    pub start_mode: StartMode,
    #[serde(default)]
    pub post_action: PostDownloadAction,
    #[serde(default)]
    pub media_type: Option<String>,
    pub media_format_id: Option<String>,
    #[serde(default)]
    pub torrent_bytes_b64: Option<String>,
    pub subtitle_langs: Option<Vec<String>>,
    pub audio_only_format: Option<String>,
    pub selected_file_indices: Option<Vec<usize>>,
    pub sequential_torrent: Option<bool>,
    #[serde(default)]
    pub tags: Vec<String>,
    pub notes: Option<String>,
    pub page_url: Option<String>,
    pub known_size: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaFormatOption {
    pub format_id: String,
    pub label: String,
    pub container: String,
    pub resolution: Option<String>,
    pub fps: Option<u32>,
    pub vcodec: Option<String>,
    pub acodec: Option<String>,
    pub filesize_approx: Option<u64>,
    pub is_audio_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SidecarStatus {
    pub available: bool,
    pub path: Option<String>,
    pub version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SidecarsStatus {
    pub yt_dlp: SidecarStatus,
    pub ffmpeg: SidecarStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaProbeFormat {
    pub format_id: String,
    pub label: String,
    pub ext: String,
    pub resolution: Option<String>,
    pub fps: Option<u32>,
    pub filesize_approx: Option<u64>,
    pub is_audio_only: bool,
    pub needs_ffmpeg_merge: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CategoryStat {
    pub category_id: String,
    pub category_name: String,
    pub color: String,
    pub count: u32,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadStatsSummary {
    pub total_downloaded_bytes: u64,
    pub total_completed_count: u32,
    pub today_bytes: u64,
    pub today_count: u32,
    pub peak_speed_bps: u64,
    pub category_breakdown: Vec<CategoryStat>,
    pub daily_history: Vec<DailyStats>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChecksumVerifyResult {
    pub algo: ChecksumAlgo,
    pub actual: String,
    pub expected: Option<String>,
    pub matched: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaProbeResult {
    pub title: String,
    pub uploader: Option<String>,
    pub duration_secs: Option<u64>,
    pub thumbnail_url: Option<String>,
    pub webpage_url: String,
    pub formats: Vec<MediaProbeFormat>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TorrentFileEntry {
    pub index: usize,
    pub path: String,
    pub size: u64,
    pub selected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProbeResult {
    pub url: String,
    pub final_url: String,
    pub file_name: String,
    pub content_type: Option<String>,
    pub size: Option<u64>,
    pub accept_ranges: bool,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub mode: StreamMode,
    pub kind: DownloadKind,
    pub suggested_category_id: String,
    pub suggested_dir: String,
    pub is_duplicate_of: Option<DownloadId>,
    pub media_formats: Vec<MediaFormatOption>,
    pub torrent_files: Vec<TorrentFileEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Category {
    pub id: String,
    pub name: String,
    pub extensions: Vec<String>,
    pub default_dir: String,
    pub color: String,
    pub domain_rules: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueConfig {
    pub id: String,
    pub name: String,
    pub max_parallel: u8,
    pub schedule_id: Option<String>,
    pub speed_limit_bps: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleConfig {
    pub id: String,
    pub name: String,
    /// "HH:MM" in 24-hour local time
    pub start_time: String,
    /// "HH:MM" in 24-hour local time
    pub stop_time: Option<String>,
    /// 0 = Sunday .. 6 = Saturday
    pub days_of_week: Vec<u8>,
    pub repeat: bool,
    pub action_on_finish: FinishScheduleAction,
    pub speed_limit_during_bps: Option<u64>,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiteRule {
    pub id: String,
    pub domain_pattern: String,
    pub headers: BTreeMap<String, String>,
    pub max_connections: Option<u8>,
    pub user_agent: Option<String>,
    pub proxy: Option<ProxyConfig>,
    pub default_dir: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DailyStats {
    pub date: String,
    pub bytes_down: u64,
    pub bytes_up: u64,
    pub downloads_count: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    #[default]
    System,
    Dark,
    Light,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimeOfDaySpeedRule {
    pub enabled: bool,
    pub start_time: String,
    pub end_time: String,
    pub limit_bps: u64,
}

fn default_max_network_retries() -> u8 {
    5
}

fn default_queue_id() -> String {
    "main".into()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppSettings {
    pub default_download_dir: String,
    pub default_connections: u8,
    pub max_global_connections: u16,
    pub global_speed_limit_bps: Option<u64>,
    pub speed_limiter_enabled: bool,
    pub time_of_day_speed_rule: Option<TimeOfDaySpeedRule>,
    pub theme: ThemeMode,
    pub compact_density: bool,
    pub reduce_motion: bool,
    pub close_to_tray: bool,
    pub start_minimized: bool,
    pub clipboard_monitor: bool,
    pub show_mini_widget: bool,
    pub prevent_sleep_while_downloading: bool,
    pub write_mark_of_the_web: bool,
    pub antivirus_enabled: bool,
    pub antivirus_command: String,
    pub sound_on_complete: bool,
    pub toast_on_complete: bool,
    pub weekly_update_check: bool,
    pub conflict_policy: ConflictPolicy,
    pub proxy: ProxyConfig,
    pub language: String,
    pub onboarding_completed: bool,
    pub torrent_seeding_ratio_limit: Option<u32>,
    pub torrent_seeding_minutes_limit: Option<u32>,
    #[serde(default = "default_max_network_retries")]
    pub max_network_retries: u8,
    #[serde(default = "default_queue_id")]
    pub default_queue_id: String,
    #[serde(default)]
    pub default_post_queue_action: FinishScheduleAction,
    #[serde(default)]
    pub yt_dlp_path: Option<String>,
    #[serde(default)]
    pub ffmpeg_path: Option<String>,
    #[serde(default)]
    pub temp_dir: String,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            default_download_dir: "C:\\Downloads".into(),
            temp_dir: String::new(),
            default_connections: 8,
            max_global_connections: 64,
            global_speed_limit_bps: None,
            speed_limiter_enabled: false,
            time_of_day_speed_rule: None,
            theme: ThemeMode::Dark,
            compact_density: false,
            reduce_motion: false,
            close_to_tray: true,
            start_minimized: false,
            clipboard_monitor: true,
            show_mini_widget: false,
            prevent_sleep_while_downloading: true,
            write_mark_of_the_web: true,
            antivirus_enabled: false,
            antivirus_command: String::new(),
            sound_on_complete: true,
            toast_on_complete: true,
            weekly_update_check: true,
            conflict_policy: ConflictPolicy::Rename,
            proxy: ProxyConfig::default(),
            language: "en".into(),
            onboarding_completed: false,
            torrent_seeding_ratio_limit: Some(100),
            torrent_seeding_minutes_limit: Some(60),
            max_network_retries: 5,
            default_queue_id: "main".into(),
            default_post_queue_action: FinishScheduleAction::None,
            yt_dlp_path: None,
            ffmpeg_path: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiteGrabberRequest {
    pub start_url: String,
    pub max_depth: u8,
    pub same_domain_only: bool,
    pub respect_robots_txt: bool,
    pub include_patterns: Vec<String>,
    pub exclude_patterns: Vec<String>,
    pub allowed_extensions: Vec<String>,
    pub min_size_bytes: Option<u64>,
    pub max_size_bytes: Option<u64>,
    pub max_files: usize,
    pub concurrency: u8,
    pub politeness_delay_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrabbedFileCandidate {
    pub url: String,
    pub file_name: String,
    pub depth: u8,
    pub content_type: Option<String>,
    pub size: Option<u64>,
    pub category_id: String,
    pub selected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkCheckItem {
    pub url: String,
    pub alive: bool,
    pub status_code: Option<u16>,
    pub file_name: Option<String>,
    pub size: Option<u64>,
    pub accept_ranges: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SniffedMediaItem {
    pub id: String,
    pub tab_id: i64,
    pub tab_url: String,
    pub tab_title: String,
    pub media_url: String,
    pub content_type: String,
    pub size: Option<u64>,
    pub kind: DownloadKind,
    pub detected_at: i64,
    pub headers: BTreeMap<String, String>,
}
