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
    },
    OpenFile {
        path: String,
    },
    LogClientError {
        message: String,
        stack: Option<String>,
    },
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

/// Wire messages exchanged between the Firefox WebExtension and `fluxa-host` over Native Messaging.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ExtensionToHostMessage {
    Handshake {
        extension_version: String,
    },
    CaptureDownload {
        url: String,
        file_name: Option<String>,
        referer: Option<String>,
        user_agent: Option<String>,
        cookies: Option<String>,
        headers: BTreeMap<String, String>,
        size: Option<u64>,
        content_type: Option<String>,
        page_url: Option<String>,
        open_dialog: bool,
    },
    SniffedMedia(SniffedMediaItem),
    GetTabMedia {
        tab_id: i64,
    },
    BatchLinks {
        urls: Vec<String>,
        referer: Option<String>,
        cookies: Option<String>,
        page_url: Option<String>,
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
    HandshakeAck {
        app_name: String,
        host_version: String,
        core_running: bool,
    },
    DownloadAccepted {
        download_id: DownloadId,
    },
    TabMediaList {
        tab_id: i64,
        items: Vec<SniffedMediaItem>,
    },
    RequestLinkRefresh {
        download_id: DownloadId,
        page_url: String,
    },
    Error {
        message: String,
    },
}

#[allow(dead_code)]
pub type GrabberPreviewList = Vec<GrabbedFileCandidate>;
#[allow(dead_code)]
pub type LinkCheckList = Vec<LinkCheckItem>;
