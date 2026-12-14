//! Typed command and event contracts between the UI / Native Host and `fluxa-core`.
//! Blueprint §3 & §16: "The UI never touches sockets or files. It sends commands
//! and subscribes to events. Progress events are batched at 4 to 10 Hz."

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::models::{
    AddDownloadRequest, AppSettings, Category, ChecksumAlgo, ConflictPolicy, DailyStats,
    DownloadId, DownloadItem, DownloadStatus, FinishScheduleAction, GrabbedFileCandidate,
    LinkCheckItem, PostDownloadAction, QueueConfig, ScheduleConfig, SegmentView, SiteGrabberRequest,
    SiteRule, SniffedMediaItem,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgressDiff {
    pub id: DownloadId,
    #[serde(default)]
    pub revision: u64,
    pub downloaded: u64,
    pub size: Option<u64>,
    pub speed_bps: u64,
    pub eta_secs: Option<u64>,
    pub status: DownloadStatus,
    pub error: Option<String>,
    pub segments: Vec<SegmentView>,
    #[serde(default)]
    pub upload_speed_bps: Option<u64>,
    #[serde(default)]
    pub peers: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgressBatchPayload {
    pub timestamp_ms: i64,
    pub global_speed_bps: u64,
    pub active_count: usize,
    pub diffs: Vec<ProgressDiff>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InitialStateSnapshot {
    pub downloads: Vec<DownloadItem>,
    pub categories: Vec<Category>,
    pub queues: Vec<QueueConfig>,
    pub schedules: Vec<ScheduleConfig>,
    pub site_rules: Vec<SiteRule>,
    pub stats_daily: Vec<DailyStats>,
    pub settings: AppSettings,
    pub sniffed_media: Vec<SniffedMediaItem>,
    pub portable_mode: bool,
    pub data_dir: String,
    #[serde(default)]
    pub pending_captures: Vec<AddDownloadRequest>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "command", content = "payload", rename_all = "snake_case")]
pub enum CoreCommand {
    GetInitialState,
    ProbeUrl {
        url: String,
        headers: BTreeMap<String, String>,
        cookies: Option<String>,
    },
    AddDownload(Box<AddDownloadRequest>),
    AddBatch {
        requests: Vec<AddDownloadRequest>,
    },
    PauseDownload {
        id: DownloadId,
    },
    ResumeDownload {
        id: DownloadId,
    },
    PauseAll,
    ResumeAll,
    CancelDownload {
        id: DownloadId,
        delete_partial_file: bool,
    },
    DeleteDownload {
        id: DownloadId,
        delete_file_on_disk: bool,
    },
    RetryDownload {
        id: DownloadId,
    },
    RestartDownload {
        id: DownloadId,
    },
    RefreshExpiredLink {
        id: DownloadId,
        new_url: String,
        cookies: Option<String>,
        headers: BTreeMap<String, String>,
    },
    ResolveRemoteChangedDecision {
        id: DownloadId,
        restart_from_scratch: bool,
    },
    ResolveConflict {
        id: DownloadId,
        policy: ConflictPolicy,
    },
    SetGlobalSpeedLimit {
        limit_bps: Option<u64>,
        enabled: bool,
    },
    SetDownloadSpeedLimit {
        id: DownloadId,
        limit_bps: Option<u64>,
    },
    SetDownloadConnections {
        id: DownloadId,
        max_connections: u8,
    },
    UpdateDownloadMeta {
        id: DownloadId,
        tags: Vec<String>,
        rating: u8,
        notes: String,
        #[serde(default)]
        post_action: Option<PostDownloadAction>,
    },
    UpsertCategory(Category),
    DeleteCategory {
        id: String,
    },
    UpsertQueue(QueueConfig),
    DeleteQueue {
        id: String,
    },
    MoveDownloadToQueue {
        id: DownloadId,
        queue_id: String,
    },
    ReorderQueue {
        queue_id: String,
        ordered_download_ids: Vec<DownloadId>,
    },
    StartQueue {
        queue_id: String,
    },
    StopQueue {
        queue_id: String,
    },
    UpsertSchedule(ScheduleConfig),
    DeleteSchedule {
        id: String,
    },
    CancelFinishActionCountdown,
    TriggerFinishAction {
        action: FinishScheduleAction,
        countdown_seconds: Option<u16>,
    },
    UpsertSiteRule(SiteRule),
    DeleteSiteRule {
        id: String,
    },
    UpdateSettings(Box<AppSettings>),
    ExpandBatchPattern {
        pattern: String,
    },
    CheckLinks {
        urls: Vec<String>,
    },
    PreviewSiteGrabber(SiteGrabberRequest),
    ComputeFileChecksum {
        id: DownloadId,
        algo: ChecksumAlgo,
    },
    VerifyChecksum {
        id: DownloadId,
        algo: ChecksumAlgo,
        #[serde(default)]
        expected: Option<String>,
    },
    ExportBackup {
        destination_path: String,
    },
    ImportBackup {
        source_path: String,
    },
    ImportExternalUrls {
        format: String,
        content: String,
    },
    SearchDownloads {
        query: String,
    },
    CheckWeeklyRelease,
    UpdateYtDlpBinary,
    OpenFolder {
        path: String,
        #[serde(default)]
        download_id: Option<String>,
    },
    OpenFile {
        path: String,
        #[serde(default)]
        download_id: Option<String>,
    },
    LogClientError {
        message: String,
        stack: Option<String>,
    },
    GetNativeHostStatus,
    InstallFirefoxNativeHost,
    SetExtraChromiumExtensionIds {
        ids: Vec<String>,
    },
    GetSidecarStatus,
    GetStats,
    ProbeMediaUrl {
        url: String,
        cookies: Option<String>,
        referrer: Option<String>,
        user_agent: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeHostStatus {
    pub registered: bool,
    pub manifest_path: String,
    pub host_exe_path: String,
    pub host_exists: bool,
    pub valid: bool,
    #[serde(default)]
    pub chromium_manifest_path: Option<String>,
    #[serde(default)]
    pub chromium_registered: bool,
    #[serde(default)]
    pub chromium_valid: bool,
    #[serde(default)]
    pub chromium_extension_id: Option<String>,
    #[serde(default)]
    pub extra_chromium_extension_ids: Vec<String>,
    #[serde(default)]
    pub registered_browsers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", content = "payload", rename_all = "snake_case")]
pub enum CoreEvent {
    ProgressBatch(ProgressBatchPayload),
    DownloadUpserted(Box<DownloadItem>),
    DownloadRemoved {
        id: DownloadId,
    },
    DownloadCompletedToast {
        id: DownloadId,
        file_name: String,
        dir: String,
        size: u64,
        is_image: bool,
    },
    ClipboardUrlDetected {
        url: String,
    },
    BrowserCaptureRequested(Box<AddDownloadRequest>),
    MediaSniffed(SniffedMediaItem),
    ScheduleCountdownStarted {
        action: FinishScheduleAction,
        seconds_remaining: u16,
    },
    ScheduleCountdownCancelled,
    SettingsUpdated(Box<AppSettings>),
    StatsUpdated(Vec<DailyStats>),
    UpdateNotice {
        latest_version: String,
        release_url: String,
    },
}

pub const MAX_NATIVE_MESSAGE_BYTES: usize = 1024 * 1024;

fn default_true() -> bool {
    true
}

fn default_false() -> bool {
    false
}

/// Wire messages exchanged between the Firefox WebExtension and `fluxa-host` over Native Messaging.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ExtensionToHostMessage {
    #[serde(alias = "status")]
    Ping,
    #[serde(alias = "open_desktop_app")]
    OpenApp,
    Handshake {
        extension_version: String,
    },
    #[serde(alias = "add_download")]
    CaptureDownload {
        url: String,
        #[serde(alias = "filename", default)]
        file_name: Option<String>,
        #[serde(alias = "referrer", default)]
        referer: Option<String>,
        #[serde(default)]
        user_agent: Option<String>,
        #[serde(default)]
        cookies: Option<String>,
        #[serde(default)]
        headers: BTreeMap<String, String>,
        #[serde(default)]
        size: Option<u64>,
        #[serde(default)]
        content_type: Option<String>,
        #[serde(default)]
        page_url: Option<String>,
        #[serde(alias = "show_dialog", default)]
        open_dialog: bool,
        #[serde(default)]
        queue_id: Option<String>,
        #[serde(default)]
        media_type: Option<String>,
        #[serde(default)]
        auto_start: Option<bool>,
    },
    SniffedMedia(SniffedMediaItem),
    GetTabMedia {
        tab_id: i64,
    },
    #[serde(alias = "batch_add_downloads")]
    BatchLinks {
        urls: Vec<String>,
        #[serde(alias = "referrer", default)]
        referer: Option<String>,
        #[serde(default)]
        cookies: Option<String>,
        #[serde(default)]
        page_url: Option<String>,
        #[serde(default)]
        queue_id: Option<String>,
        #[serde(default)]
        auto_start: Option<bool>,
    },
    SupplyRefreshedLink {
        download_id: DownloadId,
        new_url: String,
        cookies: Option<String>,
        headers: BTreeMap<String, String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostToExtensionMessage {
    #[serde(rename = "status_ack")]
    StatusAck {
        #[serde(default = "default_true")]
        ok: bool,
        app_name: String,
        version: String,
        connected: bool,
        active_downloads: u32,
    },
    #[serde(rename = "handshake_ack")]
    HandshakeAck {
        #[serde(default = "default_true")]
        ok: bool,
        app_name: String,
        host_version: String,
        core_running: bool,
    },
    #[serde(rename = "download_accepted")]
    DownloadAccepted {
        #[serde(default = "default_true")]
        ok: bool,
        download_id: DownloadId,
    },
    #[serde(rename = "tab_media_list")]
    TabMediaList {
        #[serde(default = "default_true")]
        ok: bool,
        tab_id: i64,
        items: Vec<SniffedMediaItem>,
    },
    #[serde(rename = "request_link_refresh")]
    RequestLinkRefresh {
        #[serde(default = "default_true")]
        ok: bool,
        download_id: DownloadId,
        page_url: String,
    },
    #[serde(rename = "error")]
    Error {
        #[serde(default = "default_false")]
        ok: bool,
        #[serde(default)]
        error: String,
        message: String,
    },
}

#[allow(dead_code)]
pub type GrabberPreviewList = Vec<GrabbedFileCandidate>;
#[allow(dead_code)]
pub type LinkCheckList = Vec<LinkCheckItem>;

/// Validates URLs and parameters in incoming extension messages (Blueprint §11).
pub fn validate_extension_message(msg: &ExtensionToHostMessage) -> crate::FluxaResult<()> {
    match msg {
        ExtensionToHostMessage::Ping | ExtensionToHostMessage::OpenApp => Ok(()),
        ExtensionToHostMessage::Handshake { extension_version } => {
            if extension_version.is_empty() || extension_version.len() > 32 {
                return Err(crate::FluxaError::SecurityViolation(
                    "Invalid extension_version".into(),
                ));
            }
            Ok(())
        }
        ExtensionToHostMessage::CaptureDownload { url, file_name, .. } => {
            validate_downloadable_url(url)?;
            if let Some(name) = file_name {
                if name.len() > 255 {
                    return Err(crate::FluxaError::SecurityViolation(format!(
                        "Invalid captured filename: length {} exceeds limit (255)",
                        name.len()
                    )));
                }
                if name.contains("..") || name.contains('/') || name.contains('\\') {
                    return Err(crate::FluxaError::SecurityViolation(format!(
                        "Invalid captured filename: path traversal characters not allowed in '{name}'"
                    )));
                }
            }
            Ok(())
        }
        ExtensionToHostMessage::SniffedMedia(item) => validate_downloadable_url(&item.media_url),
        ExtensionToHostMessage::GetTabMedia { .. } => Ok(()),
        ExtensionToHostMessage::BatchLinks { urls, .. } => {
            if urls.len() > 5000 {
                return Err(crate::FluxaError::SecurityViolation(
                    "Batch link count exceeds safety limit".into(),
                ));
            }
            for u in urls {
                validate_downloadable_url(u)?;
            }
            Ok(())
        }
        ExtensionToHostMessage::SupplyRefreshedLink { new_url, .. } => {
            validate_downloadable_url(new_url)
        }
    }
}

fn validate_downloadable_url(url_str: &str) -> crate::FluxaResult<()> {
    let parsed = url::Url::parse(url_str)
        .map_err(|e| crate::FluxaError::SecurityViolation(format!("Invalid URL '{url_str}': {e}")))?;
    match parsed.scheme() {
        "http" | "https" | "ftp" | "ftps" | "sftp" | "magnet" => Ok(()),
        other => Err(crate::FluxaError::SecurityViolation(format!(
            "Invalid URL scheme '{other}': disallowed scheme from extension"
        ))),
    }
}
