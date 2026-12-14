//! Central `CoreManager` coordinating SQLite storage, the multi-connection engine,
//! media/torrent workers, queues, site rules, and batched UI events.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use fluxa_common::{
    AddDownloadRequest, ConflictPolicy, CoreCommand, CoreEvent, DownloadId, DownloadItem,
    DownloadKind, DownloadStatus, ExtensionToHostMessage, FinishScheduleAction, FluxaError,
    FluxaResult, HostToExtensionMessage, InitialStateSnapshot, ProgressDiff,
    SegmentView, SniffedMediaItem, StartMode, StreamMode,
};
use fluxa_engine::{
    classify_download_kind, compute_file_checksum, filename_from_url, parse_metalink_xml,
    probe_url, resolve_output_path, run_http_download_job, sanitize_windows_filename,
    EngineJobConfig, HierarchicalLimiter, JobControlHandle, TokenBucketLimiter,
};
use fluxa_media::{
    download_dash_stream_with_ffmpeg, download_hls_stream_with_ffmpeg, YtDlpExtraOptions,
};
use parking_lot::Mutex;
use tokio::sync::broadcast;
use uuid::Uuid;

use crate::db::{resolve_data_directory, DownloadExecutionExtras, StorageDb};
use crate::event_batcher::EventBatcher;
use crate::grabber_batch::{
    check_links_batch, crawl_site_grabber, expand_batch_pattern, match_category_for_extension,
    parse_external_import_urls, read_backup_file, write_backup_file, FluxaBackupArchive,
};
use crate::ipc::check_github_release_if_newer;
use crate::post_actions::{execute_post_download_action, run_antivirus_scan};
use crate::scheduler::{FinishCountdownHandle, PowerController, WindowsPowerController};

#[derive(Clone)]
pub struct ActiveWorker {
    pub generation: u64,
    pub ctrl: JobControlHandle,
    pub stopping: bool,
    pub relaunch_on_exit: bool,
    pub local_limiter: Option<TokenBucketLimiter>,
}

type ScheduleTriggerMap = HashMap<String, (u8, u8, u8)>;

pub struct CoreManager {
    pub db: Arc<StorageDb>,
    pub data_dir: PathBuf,
    pub portable_mode: bool,
    pub global_limiter: TokenBucketLimiter,
    queue_limiters: Arc<Mutex<HashMap<String, TokenBucketLimiter>>>,
    pub batcher: EventBatcher,
    pub event_tx: broadcast::Sender<CoreEvent>,
    pub(crate) active_controls: Arc<Mutex<BTreeMap<DownloadId, ActiveWorker>>>,
    pub next_worker_generation: Arc<std::sync::atomic::AtomicU64>,
    sniffed_media: Arc<Mutex<std::collections::VecDeque<SniffedMediaItem>>>,
    pending_captures: Arc<Mutex<std::collections::VecDeque<AddDownloadRequest>>>,
    ui_ready: AtomicBool,
    countdown_handle: Arc<Mutex<Option<FinishCountdownHandle>>>,
    power_controller: Arc<parking_lot::RwLock<Arc<dyn PowerController>>>,
    clock: Arc<parking_lot::RwLock<Arc<dyn crate::scheduler::Clock>>>,
    revisions: Arc<Mutex<BTreeMap<DownloadId, u64>>>,
    emitter_started: AtomicBool,
    pub max_network_retries_override: Arc<parking_lot::RwLock<Option<u8>>>,
    pub retry_backoff_base_ms: Arc<parking_lot::RwLock<Option<u64>>>,
    pub chunk_stall_timeout_override: Arc<parking_lot::RwLock<Option<Duration>>>,
    cancelled_ids: Arc<Mutex<HashSet<DownloadId>>>,
    stopped_queues: Arc<Mutex<HashSet<String>>>,
    last_triggered_schedule: Arc<Mutex<ScheduleTriggerMap>>,
    active_schedule_windows: Arc<Mutex<HashSet<String>>>,
    in_flight_tasks: Arc<Mutex<HashSet<DownloadId>>>,
    pub duplicate_worker_spawns: Arc<std::sync::atomic::AtomicU64>,
    pub ipc_pipe_name_override: Arc<parking_lot::Mutex<Option<String>>>,
    pub torrent_mgr: Arc<fluxa_torrent::TorrentSessionManager>,
    pub downloads: Arc<parking_lot::RwLock<HashMap<DownloadId, DownloadItem>>>,
    pub peak_speed_bps: Arc<std::sync::atomic::AtomicU64>,
    focus_tx: broadcast::Sender<()>,
    focus_requests: std::sync::atomic::AtomicU64,
}

pub static TICKER_COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static TICKER_ZERO: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static SYNC_COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static SYNC_ZERO: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static SINGLE_COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static SINGLE_ZERO: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static TOTAL_PROGRESS_CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[derive(Debug, Clone)]
pub struct ProgressLogRateLimiter {
    last_speed_is_zero: Option<bool>,
    last_log_instant: Option<std::time::Instant>,
}

impl Default for ProgressLogRateLimiter {
    fn default() -> Self {
        Self::new()
    }
}

impl ProgressLogRateLimiter {
    pub fn new() -> Self {
        Self {
            last_speed_is_zero: None,
            last_log_instant: None,
        }
    }

    pub fn should_log(&mut self, speed_bps: u64, now: std::time::Instant) -> bool {
        let is_zero = speed_bps == 0;
        let transition = match self.last_speed_is_zero {
            None => true,
            Some(was_zero) => was_zero != is_zero,
        };
        let periodic = match self.last_log_instant {
            None => true,
            Some(last_time) => now.duration_since(last_time) >= Duration::from_secs(30),
        };

        if transition || periodic {
            self.last_speed_is_zero = Some(is_zero);
            self.last_log_instant = Some(now);
            true
        } else {
            false
        }
    }
}

struct RollingSpeedTracker {
    started_at: std::time::Instant,
    last_sample_at: std::time::Instant,
    last_bytes: u64,
    smoothed_bps: f64,
}

impl RollingSpeedTracker {
    fn new(initial_bytes: u64) -> Self {
        let now = std::time::Instant::now();
        Self {
            started_at: now,
            last_sample_at: now,
            last_bytes: initial_bytes,
            smoothed_bps: 0.0,
        }
    }

    fn update(&mut self, bytes: u64, total_bytes: Option<u64>) -> (u64, Option<u64>) {
        let now = std::time::Instant::now();
        let dt = now.duration_since(self.last_sample_at).as_secs_f64();
        if dt >= 0.05 && bytes >= self.last_bytes {
            let delta = bytes.saturating_sub(self.last_bytes);
            if delta > 0 {
                let inst_bps = delta as f64 / dt;
                self.smoothed_bps = if self.smoothed_bps <= 0.0 {
                    inst_bps
                } else {
                    self.smoothed_bps * 0.65 + inst_bps * 0.35
                };
            }
            self.last_sample_at = now;
            self.last_bytes = bytes;
        } else if self.smoothed_bps <= 0.0 && bytes > self.last_bytes {
            let total_dt = now.duration_since(self.started_at).as_secs_f64().max(0.001);
            self.smoothed_bps = bytes.saturating_sub(self.last_bytes) as f64 / total_dt;
        }

        let speed_bps = self.smoothed_bps.round() as u64;
        let eta_secs = total_bytes.and_then(|tot| {
            if tot <= bytes {
                Some(0)
            } else {
                (tot - bytes).checked_div(speed_bps)
            }
        });
        (speed_bps, eta_secs)
    }
}

struct InFlightGuard {
    set: Arc<Mutex<HashSet<DownloadId>>>,
    id: DownloadId,
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        self.set.lock().remove(&self.id);
    }
}

impl CoreManager {
    pub fn new(db: Arc<StorageDb>, data_dir: PathBuf, portable_mode: bool) -> Arc<Self> {
        crate::logging::init_logging(&data_dir);
        fluxa_media::cleanup_stale_cookie_temp_files(&data_dir);
        let settings = db
            .load_settings()
            .unwrap_or_else(|_| StorageDb::default_settings());
        let initial_limit = if settings.speed_limiter_enabled {
            settings.global_speed_limit_bps
        } else {
            None
        };
        let (event_tx, _) = broadcast::channel(512);
        let (focus_tx, _) = broadcast::channel(32);
        let initial_downloads: HashMap<DownloadId, DownloadItem> = db
            .list_downloads()
            .unwrap_or_default()
            .into_iter()
            .map(|d| (d.id.clone(), d))
            .collect();
        let mgr = Arc::new(Self {
            db,
            data_dir: data_dir.clone(),
            portable_mode,
            global_limiter: TokenBucketLimiter::new(initial_limit),
            queue_limiters: Arc::new(Mutex::new(HashMap::new())),
            batcher: EventBatcher::new(),
            event_tx,
            active_controls: Arc::new(Mutex::new(BTreeMap::new())),
            next_worker_generation: Arc::new(std::sync::atomic::AtomicU64::new(1)),
            sniffed_media: Arc::new(Mutex::new(std::collections::VecDeque::new())),
            pending_captures: Arc::new(Mutex::new(std::collections::VecDeque::new())),
            ui_ready: AtomicBool::new(false),
            countdown_handle: Arc::new(Mutex::new(None)),
            power_controller: Arc::new(parking_lot::RwLock::new(Arc::new(WindowsPowerController))),
            clock: Arc::new(parking_lot::RwLock::new(Arc::new(
                crate::scheduler::SystemClock,
            ))),
            revisions: Arc::new(Mutex::new(BTreeMap::new())),
            emitter_started: AtomicBool::new(false),
            max_network_retries_override: Arc::new(parking_lot::RwLock::new(None)),
            retry_backoff_base_ms: Arc::new(parking_lot::RwLock::new(None)),
            chunk_stall_timeout_override: Arc::new(parking_lot::RwLock::new(None)),
            cancelled_ids: Arc::new(Mutex::new(HashSet::new())),
            stopped_queues: Arc::new(Mutex::new(HashSet::new())),
            last_triggered_schedule: Arc::new(Mutex::new(HashMap::new())),
            active_schedule_windows: Arc::new(Mutex::new(HashSet::new())),
            in_flight_tasks: Arc::new(Mutex::new(HashSet::new())),
            duplicate_worker_spawns: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            ipc_pipe_name_override: Arc::new(parking_lot::Mutex::new(None)),
            torrent_mgr: Arc::new(fluxa_torrent::TorrentSessionManager::new(data_dir.join("torrents"))),
            downloads: Arc::new(parking_lot::RwLock::new(initial_downloads)),
            peak_speed_bps: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            focus_tx,
            focus_requests: std::sync::atomic::AtomicU64::new(0),
        });

        // Reconcile interrupted/orphaned downloads on startup before any events or snapshot
        mgr.reconcile_startup_downloads();
        mgr.refresh_effective_speed_limits();

        // If a Tokio runtime is already running on this thread (e.g. in tests or async tasks),
        // spawn the progress batch emitter loop automatically. Otherwise, callers outside a Tokio
        // runtime (like Tauri's sync setup hook) will start it via `mgr.start_event_loop()` inside
        // Tauri's async runtime.
        if tokio::runtime::Handle::try_current().is_ok() {
            mgr.start_event_loop();
        }

        mgr
    }

    /// Starts the background progress batch emitter loop (6.7 Hz / 150 ms).
    /// Safe to call multiple times (idempotent); only the first call spawns the background worker.
    pub fn start_event_loop(self: &Arc<Self>) {
        if self.emitter_started.swap(true, Ordering::SeqCst) {
            return;
        }
        let mgr_weak = Arc::downgrade(self);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(150)).await;
                let Some(m) = mgr_weak.upgrade() else {
                    break;
                };
                if let Some(ev) = m.batcher.flush_batch() {
                    if let CoreEvent::ProgressBatch(ref payload) = ev {
                        m.peak_speed_bps
                            .fetch_max(payload.global_speed_bps, Ordering::Relaxed);
                    }
                    let _ = m.event_tx.send(ev);
                }
            }
        });

        let mgr_sched = Arc::downgrade(self);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(1)).await;
                let Some(m) = mgr_sched.upgrade() else {
                    break;
                };
                m.check_schedules();
            }
        });

        #[cfg(windows)]
        {
            let mgr_ipc = Arc::clone(self);
            tokio::spawn(async move {
                use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
                use tokio::net::windows::named_pipe::ServerOptions;

                let max_line_bytes = fluxa_common::MAX_NATIVE_MESSAGE_BYTES + 4096;
                let mut current_pipe_name;
                let mut server = loop {
                    current_pipe_name = mgr_ipc.get_ipc_pipe_name();
                    match create_owner_only_named_pipe(
                        &current_pipe_name,
                        true,
                        ServerOptions::new(),
                    ) {
                        Ok(s) => break s,
                        Err(e) => {
                            crate::log_warn!(
                                "Named pipe initial creation failed on {current_pipe_name}: {e}; retrying"
                            );
                            tokio::time::sleep(Duration::from_millis(500)).await;
                        }
                    }
                };

                loop {
                    let configured_name = mgr_ipc.get_ipc_pipe_name();
                    if configured_name != current_pipe_name {
                        current_pipe_name = configured_name;
                        match create_owner_only_named_pipe(
                            &current_pipe_name,
                            true,
                            ServerOptions::new(),
                        ) {
                            Ok(s) => server = s,
                            Err(_) => {
                                tokio::time::sleep(Duration::from_millis(200)).await;
                                continue;
                            }
                        }
                    }

                    if server.connect().await.is_err() {
                        if let Ok(next) = create_owner_only_named_pipe(
                            &current_pipe_name,
                            false,
                            ServerOptions::new(),
                        ) {
                            server = next;
                        } else {
                            tokio::time::sleep(Duration::from_millis(100)).await;
                        }
                        continue;
                    }

                    // Pre-create the next pipe server instance immediately BEFORE spawning the
                    // connected client handler so back-to-back native messages never hit an accept gap.
                    let next_server = loop {
                        match create_owner_only_named_pipe(
                            &current_pipe_name,
                            false,
                            ServerOptions::new(),
                        ) {
                            Ok(s) => break s,
                            Err(e) => {
                                crate::log_warn!(
                                    "Named pipe next-instance creation failed on {current_pipe_name}: {e}; retrying"
                                );
                                tokio::time::sleep(Duration::from_millis(50)).await;
                            }
                        }
                    };
                    let connected_server = std::mem::replace(&mut server, next_server);

                    let m_conn = Arc::clone(&mgr_ipc);
                    tokio::spawn(async move {
                        let mut reader = BufReader::new(connected_server);
                        let mut line = String::new();
                        loop {
                            line.clear();
                            let n = {
                                let mut limited = (&mut reader).take(max_line_bytes as u64);
                                limited.read_line(&mut line).await.unwrap_or(0)
                            };
                            if n == 0 {
                                break;
                            }
                            if line.len() >= max_line_bytes && !line.ends_with('\n') {
                                let err_reply = HostToExtensionMessage::Error {
                                    ok: false,
                                    error: "security_violation".into(),
                                    message: format!(
                                        "IPC message exceeds maximum size of {max_line_bytes} bytes"
                                    ),
                                };
                                if let Ok(mut json) = serde_json::to_string(&err_reply) {
                                    json.push('\n');
                                    let _ = reader.get_mut().write_all(json.as_bytes()).await;
                                    let _ = reader.get_mut().flush().await;
                                }
                                break;
                            }
                            let reply = m_conn.handle_extension_message(&line).await;
                            if let Ok(mut json) = serde_json::to_string(&reply) {
                                json.push('\n');
                                let _ = reader.get_mut().write_all(json.as_bytes()).await;
                                let _ = reader.get_mut().flush().await;
                            }
                        }
                    });
                }
            });
        }
    }

    /// Alias for `start_event_loop`.
    pub fn start_batch_emitter(self: &Arc<Self>) {
        self.start_event_loop();
    }

    pub fn open_default() -> FluxaResult<Arc<Self>> {
        let (data_dir, portable) = resolve_data_directory();
        crate::logging::init_logging(&data_dir);
        let db_path = data_dir.join("fluxa.db");
        crate::log_info!(
            "Fluxa startup: data_dir={}, db_path={}, portable={}",
            data_dir.display(),
            db_path.display(),
            portable
        );
        let db = Arc::new(StorageDb::open(&db_path)?);
        Ok(Self::new(db, data_dir, portable))
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<CoreEvent> {
        self.event_tx.subscribe()
    }

    pub fn get_or_create_queue_limiter(&self, queue_id: &str) -> TokenBucketLimiter {
        let mut map = self.queue_limiters.lock();
        if let Some(lim) = map.get(queue_id) {
            return lim.clone();
        }
        let configured = self
            .db
            .list_queues()
            .ok()
            .and_then(|qs| qs.into_iter().find(|q| q.id == queue_id))
            .and_then(|q| q.speed_limit_bps);
        let lim = TokenBucketLimiter::new(configured);
        map.insert(queue_id.to_string(), lim.clone());
        lim
    }

    pub fn refresh_effective_speed_limits(&self) {
        let Ok(settings) = self.db.load_settings() else {
            return;
        };
        let clk = self.get_clock();
        let effective_global = crate::scheduler::effective_global_speed_limit(
            settings.speed_limiter_enabled,
            settings.global_speed_limit_bps,
            settings.time_of_day_speed_rule.as_ref(),
            clk.as_ref(),
        );
        self.global_limiter.set_limit(effective_global);

        if let (Ok(queues), Ok(schedules)) = (self.db.list_queues(), self.db.list_schedules()) {
            let mut map = self.queue_limiters.lock();
            for q in queues {
                let sched_limit = q
                    .schedule_id
                    .as_deref()
                    .and_then(|sid| schedules.iter().find(|s| s.id == sid))
                    .filter(|s| {
                        s.enabled && crate::scheduler::is_schedule_active(s, clk.as_ref())
                    })
                    .and_then(|s| s.speed_limit_during_bps);

                let effective_q_limit = match (q.speed_limit_bps, sched_limit) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (Some(a), None) => Some(a),
                    (None, Some(b)) => Some(b),
                    (None, None) => None,
                };
                if let Some(lim) = map.get(&q.id) {
                    lim.set_limit(effective_q_limit);
                } else if effective_q_limit.is_some() {
                    map.insert(q.id.clone(), TokenBucketLimiter::new(effective_q_limit));
                }
            }
        }
    }

    pub fn check_schedules(self: &Arc<Self>) {
        self.refresh_effective_speed_limits();

        let Ok(queues) = self.db.list_queues() else {
            return;
        };
        let Ok(schedules) = self.db.list_schedules() else {
            return;
        };
        let clk = self.get_clock();
        let day = clk.now_weekday_sun0();
        let (hour, minute) = clk.now_hh_mm();

        // Prune active_schedule_windows entries for deleted, unlinked, or disabled schedules
        let valid_window_queues: HashSet<String> = queues
            .iter()
            .filter(|q| {
                q.schedule_id
                    .as_deref()
                    .and_then(|sid| schedules.iter().find(|s| s.id == sid))
                    .is_some_and(|s| {
                        s.enabled && s.stop_time.as_ref().is_some_and(|t| !t.trim().is_empty())
                    })
            })
            .map(|q| q.id.clone())
            .collect();
        self.active_schedule_windows
            .lock()
            .retain(|qid| valid_window_queues.contains(qid));

        for q in queues {
            let Some(ref sched_id) = q.schedule_id else {
                continue;
            };
            let Some(sched) = schedules.iter().find(|s| &s.id == sched_id) else {
                continue;
            };
            if !sched.enabled {
                continue;
            }

            let has_stop = sched
                .stop_time
                .as_ref()
                .is_some_and(|s| !s.trim().is_empty());

            if has_stop {
                let is_active = crate::scheduler::is_schedule_active(sched, clk.as_ref());
                let was_active = self.active_schedule_windows.lock().contains(&q.id);

                if is_active && !was_active {
                    self.active_schedule_windows.lock().insert(q.id.clone());
                    crate::log_info!(
                        "Schedule '{}' window started ({:02}:{:02}) for queue '{}'",
                        sched.name,
                        hour,
                        minute,
                        q.id
                    );
                    self.set_queue_stopped(&q.id, false);
                    self.start_queue_internal(&q.id);
                } else if !is_active && was_active {
                    self.active_schedule_windows.lock().remove(&q.id);
                    crate::log_info!(
                        "Schedule '{}' window ended ({:02}:{:02}) for queue '{}'. Stopping queue and pausing active downloads.",
                        sched.name,
                        hour,
                        minute,
                        q.id
                    );
                    self.stop_queue_internal(&q.id);
                    if !sched.repeat {
                        let mut disabled = sched.clone();
                        disabled.enabled = false;
                        let _ = self.db.upsert_schedule(&disabled);
                    }
                }
            } else if crate::scheduler::is_schedule_active(sched, clk.as_ref()) {
                let mut last = self.last_triggered_schedule.lock();
                let key = format!("{}:{}", q.id, sched.id);
                if last.get(&key) != Some(&(day, hour, minute)) {
                    last.insert(key, (day, hour, minute));
                    drop(last);
                    crate::log_info!(
                        "Schedule '{}' triggered at {:02}:{:02} (day {}) for queue '{}'",
                        sched.name,
                        hour,
                        minute,
                        day,
                        q.id
                    );
                    self.set_queue_stopped(&q.id, false);
                    self.start_queue_internal(&q.id);
                    if !sched.repeat {
                        let mut disabled = sched.clone();
                        disabled.enabled = false;
                        let _ = self.db.upsert_schedule(&disabled);
                    }
                }
            }
        }
    }

    pub fn start_queue_internal(self: &Arc<Self>, queue_id: &str) {
        self.set_queue_stopped(queue_id, false);
        let Ok(queues) = self.db.list_queues() else {
            return;
        };
        let Some(q) = queues.into_iter().find(|q| q.id == queue_id) else {
            return;
        };
        if let Ok(all) = self.db.list_downloads_for_queue_fifo(queue_id) {
            let mut to_spawn = Vec::new();
            {
                let mut controls = self.active_controls.lock();
                let active_in_q = all
                    .iter()
                    .filter(|d| {
                        controls.get(&d.id).is_some_and(|w| !w.stopping)
                            || (d.status == DownloadStatus::Downloading
                                && !controls.contains_key(&d.id))
                    })
                    .count();

                let slots = (q.max_parallel as usize).saturating_sub(active_in_q);
                let mut eligible: Vec<DownloadItem> = all
                    .into_iter()
                    .filter(|d| {
                        d.status == DownloadStatus::Paused || d.status == DownloadStatus::Queued
                    })
                    .collect();

                if let Some(ref sched_id) = q.schedule_id {
                    if let Ok(schedules) = self.db.list_schedules() {
                        if let Some(sched) = schedules.into_iter().find(|s| &s.id == sched_id) {
                            if sched.enabled && sched.stop_time.as_ref().is_some_and(|s| !s.trim().is_empty()) {
                                let clk = self.get_clock();
                                if !crate::scheduler::is_schedule_active(&sched, clk.as_ref()) {
                                    for d in eligible.iter_mut() {
                                        if d.status == DownloadStatus::Paused {
                                            d.status = DownloadStatus::Queued;
                                            d.speed_bps = 0;
                                            d.eta_secs = None;
                                            let _ = self.db.upsert_download(d, None);
                                            self.emit_upserted(d.clone());
                                        }
                                    }
                                    return;
                                }
                            }
                        }
                    }
                }

                let mut spawned_count = 0;
                for d in eligible.iter_mut() {
                    if spawned_count < slots && !controls.contains_key(&d.id) {
                        spawned_count += 1;
                        let gen = self
                            .next_worker_generation
                            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        let ctrl = JobControlHandle::new();
                        controls.insert(
                            d.id.clone(),
                            ActiveWorker {
                                generation: gen,
                                ctrl: ctrl.clone(),
                                stopping: false,
                                relaunch_on_exit: false,
                                local_limiter: None,
                            },
                        );
                        d.status = DownloadStatus::Downloading;
                        let _ = self.db.upsert_download(d, None);
                        self.emit_upserted(d.clone());
                        to_spawn.push((d.id.clone(), gen, ctrl));
                    } else if d.status == DownloadStatus::Paused {
                        d.status = DownloadStatus::Queued;
                        d.speed_bps = 0;
                        d.eta_secs = None;
                        let _ = self.db.upsert_download(d, None);
                        self.emit_upserted(d.clone());
                    }
                }
            }

            for (id, gen, ctrl) in to_spawn {
                let mgr = Arc::clone(self);
                tokio::spawn(async move {
                    let _ = mgr.execute_download_task(id, gen, ctrl).await;
                });
            }
        }
    }

    pub fn stop_queue_internal(self: &Arc<Self>, queue_id: &str) {
        self.set_queue_stopped(queue_id, true);
        let all = self
            .db
            .list_downloads_for_queue_fifo(queue_id)
            .unwrap_or_default();
        let q_ids: HashSet<DownloadId> = all.iter().map(|d| d.id.clone()).collect();

        {
            let mut controls = self.active_controls.lock();
            for (id, worker) in controls.iter_mut() {
                if q_ids.contains(id) {
                    worker.stopping = true;
                    worker.relaunch_on_exit = false;
                    worker.ctrl.pause();
                }
            }
        }

        for mut d in all {
            if d.queue_id.as_deref() == Some(queue_id)
                && (d.status == DownloadStatus::Downloading
                    || d.status == DownloadStatus::Retrying)
            {
                d.status = DownloadStatus::Paused;
                d.speed_bps = 0;
                d.eta_secs = None;
                let _ = self.safe_upsert_download(&d, None);
                self.emit_upserted(d.clone());
                self.batcher.record_diff(ProgressDiff {
                    id: d.id.clone(),
                    revision: self.next_revision(&d.id),
                    downloaded: d.downloaded,
                    size: d.size,
                    speed_bps: 0,
                    eta_secs: None,
                    status: DownloadStatus::Paused,
                    error: None,
                    segments: Vec::new(),
                    upload_speed_bps: None,
                    peers: None,
                });
            }
        }
    }

    pub fn get_effective_max_network_retries(&self) -> u8 {
        if let Ok(settings) = self.db.load_settings() {
            return settings.max_network_retries.min(20);
        }
        self.max_network_retries_override
            .read()
            .unwrap_or(5)
            .min(20)
    }

    pub fn set_max_network_retries(&self, n: u8) {
        let clamped = n.min(20);
        *self.max_network_retries_override.write() = Some(clamped);
        if let Ok(mut settings) = self.db.load_settings() {
            settings.max_network_retries = clamped;
            let _ = self.db.save_settings(&settings);
        }
    }

    pub fn set_retry_backoff_base_ms(&self, ms: u64) {
        *self.retry_backoff_base_ms.write() = Some(ms);
    }

    pub fn is_queue_stopped(&self, queue_id: &str) -> bool {
        self.stopped_queues.lock().contains(queue_id)
    }

    pub fn set_queue_stopped(&self, queue_id: &str, stopped: bool) {
        if stopped {
            self.stopped_queues.lock().insert(queue_id.to_string());
        } else {
            self.stopped_queues.lock().remove(queue_id);
        }
    }

    pub fn active_worker_count(&self) -> usize {
        self.active_controls.lock().len()
    }

    pub fn set_ipc_pipe_name(&self, name: Option<String>) {
        *self.ipc_pipe_name_override.lock() = name;
    }

    pub fn get_ipc_pipe_name(&self) -> String {
        self.ipc_pipe_name_override
            .lock()
            .clone()
            .or_else(|| std::env::var("FLUXA_IPC_PIPE").ok())
            .unwrap_or_else(|| fluxa_common::brand::NAMED_PIPE_PATH.to_string())
    }

    pub fn active_download_count(&self) -> u32 {
        self.active_controls.lock().len() as u32
    }

    pub fn resolve_native_host_paths(&self) -> (PathBuf, PathBuf) {
        crate::ipc::resolve_native_host_paths(&self.data_dir)
    }

    pub fn subscribe_window_focus(&self) -> broadcast::Receiver<()> {
        self.focus_tx.subscribe()
    }

    pub fn request_window_focus(&self) {
        self.focus_requests.fetch_add(1, Ordering::SeqCst);
        let _ = self.focus_tx.send(());
    }

    pub fn focus_request_count(&self) -> u64 {
        self.focus_requests.load(Ordering::SeqCst)
    }

    /// Buffers a `BrowserCaptureRequested` event during cold start (until `get_initial_state`
    /// signals the UI is mounted and drains `pending_captures`), and always emits live to any
    /// already-subscribed listeners.
    pub fn enqueue_or_emit_capture(&self, req: AddDownloadRequest) {
        const MAX_PENDING_CAPTURES: usize = 50;
        if !self.ui_ready.load(Ordering::SeqCst) {
            let mut q = self.pending_captures.lock();
            while q.len() >= MAX_PENDING_CAPTURES {
                q.pop_front();
            }
            q.push_back(req.clone());
        }
        self.emit(CoreEvent::BrowserCaptureRequested(Box::new(req)));
    }

    /// Handles a `fluxa://open` / `fluxa://add?...` deep link or direct CLI URL safely:
    /// - `fluxa://open` requests main window focus without adding a download.
    /// - `fluxa://add?...` emits `BrowserCaptureRequested` (never silent `StartNow`, ignoring `?dir=`).
    /// - Direct CLI URLs (`http://`, `https://`, `ftp://`, `magnet:`) add a download directly.
    pub async fn handle_deep_link_or_cli_arg(self: &Arc<Self>, raw: &str) -> FluxaResult<()> {
        match crate::ipc::parse_deep_link_action(raw)? {
            crate::ipc::DeepLinkAction::OpenApp => {
                self.request_window_focus();
                Ok(())
            }
            crate::ipc::DeepLinkAction::CaptureDialog(req) => {
                self.request_window_focus();
                self.enqueue_or_emit_capture(req);
                Ok(())
            }
            crate::ipc::DeepLinkAction::DirectCliAdd(req) => {
                let _ = self.add_download(req).await?;
                Ok(())
            }
        }
    }

    pub fn duplicate_worker_spawns_detected(&self) -> u64 {
        self.duplicate_worker_spawns.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Reconciles interrupted downloads on startup:
    /// Sets any download left in `Downloading`, `Probing`, `Merging`, or `Verifying` state to `Paused`,
    /// preserves downloaded bytes from segments, logs one line per row, and emits `DownloadUpserted`.
    /// Does NOT auto-start them.
    pub fn reconcile_startup_downloads(&self) {
        let all = match self.db.list_downloads() {
            Ok(list) => list,
            Err(e) => {
                crate::log_error!("Startup reconciliation: failed to load downloads: {e}");
                return;
            }
        };

        let mut downloading_cnt = 0usize;
        let mut queued_cnt = 0usize;
        let mut paused_cnt = 0usize;
        let mut completed_cnt = 0usize;
        let mut failed_cnt = 0usize;
        let mut other_cnt = 0usize;

        for item in &all {
            match item.status {
                DownloadStatus::Downloading => downloading_cnt += 1,
                DownloadStatus::Queued => queued_cnt += 1,
                DownloadStatus::Paused => paused_cnt += 1,
                DownloadStatus::Completed => completed_cnt += 1,
                DownloadStatus::Failed => failed_cnt += 1,
                _ => other_cnt += 1,
            }
            crate::log_info!(
                "Startup download: id={}, name=\"{}\", status={:?}, created_at={}",
                item.id,
                item.file_name,
                item.status,
                item.created_at
            );
        }

        crate::log_info!(
            "Startup downloads summary: total={}, downloading={}, queued={}, paused={}, completed={}, failed={}, other={}",
            all.len(),
            downloading_cnt,
            queued_cnt,
            paused_cnt,
            completed_cnt,
            failed_cnt,
            other_cnt
        );

        let mut reset_count = 0usize;
        for mut item in all {
            if matches!(
                item.status,
                DownloadStatus::Downloading
                    | DownloadStatus::Probing
                    | DownloadStatus::Merging
                    | DownloadStatus::Verifying
                    | DownloadStatus::Retrying
            ) {
                reset_count += 1;
                let segs = self.db.load_segments(&item.id).unwrap_or_default();
                if !segs.is_empty() {
                    item.downloaded = segs.iter().map(|s| s.downloaded).sum();
                    item.segments = segs
                        .into_iter()
                        .map(|s| fluxa_common::SegmentView {
                            idx: s.idx,
                            start: s.start,
                            end: s.end,
                            downloaded: s.downloaded,
                            active: false,
                            speed_bps: 0,
                        })
                        .collect();
                }
                item.status = DownloadStatus::Paused;
                item.speed_bps = 0;
                item.eta_secs = None;

                if let Err(e) = self.safe_upsert_download(&item, None) {
                    crate::log_error!(
                        "Startup reconciliation: failed to persist paused status for id={}: {e}",
                        item.id
                    );
                } else {
                    crate::log_info!(
                        "Startup reconciliation: id={}, name=\"{}\", bytes kept={}",
                        item.id,
                        item.file_name,
                        item.downloaded
                    );
                    self.emit_upserted(item);
                }
            }
        }

        crate::log_info!(
            "Startup reconciliation complete: reset {} in-flight downloads to Paused",
            reset_count
        );
    }

    pub fn emit(&self, event: CoreEvent) {
        if self.event_tx.receiver_count() > 0 {
            if let Err(e) = self.event_tx.send(event) {
                crate::log_error!(
                    "Emitted-event send failure ({} active receivers): {e}",
                    self.event_tx.receiver_count()
                );
            }
        } else {
            let _ = self.event_tx.send(event);
        }
    }

    pub fn next_revision(&self, id: &str) -> u64 {
        let mut map = self.revisions.lock();
        let entry = map.entry(id.to_string()).or_insert(0);
        *entry += 1;
        *entry
    }

    pub fn get_revision(&self, id: &str) -> u64 {
        let mut map = self.revisions.lock();
        *map.entry(id.to_string()).or_insert(1)
    }

    pub fn is_cancelled_or_deleted(&self, id: &str) -> bool {
        self.cancelled_ids.lock().contains(id)
    }

    pub fn mark_cancelled_or_deleted(&self, id: &DownloadId) {
        self.cancelled_ids.lock().insert(id.clone());
    }

    pub fn unmark_cancelled_or_deleted(&self, id: &DownloadId) {
        self.cancelled_ids.lock().remove(id);
    }

    pub fn safe_upsert_download(
        &self,
        item: &DownloadItem,
        cookies: Option<&str>,
    ) -> FluxaResult<()> {
        if self.is_cancelled_or_deleted(&item.id) {
            crate::log_debug!(
                "safe_upsert_download: dropped DB write for cancelled/deleted download id={}",
                item.id
            );
            return Ok(());
        }
        let mut item = item.clone();
        if let Ok(Some((queue_id, created_at))) = self.db.get_download_queue_and_created_at(&item.id)
        {
            item.queue_id = queue_id;
            item.created_at = created_at;
        }
        self.downloads.write().insert(item.id.clone(), item.clone());
        self.db.upsert_download(&item, cookies)
    }

    pub fn set_chunk_stall_timeout(&self, timeout: Option<Duration>) {
        *self.chunk_stall_timeout_override.write() = timeout;
    }

    pub fn emit_upserted(&self, mut item: DownloadItem) {
        if self.is_cancelled_or_deleted(&item.id) {
            return;
        }
        if let Ok(Some((queue_id, created_at))) = self.db.get_download_queue_and_created_at(&item.id)
        {
            item.queue_id = queue_id;
            item.created_at = created_at;
        }
        item.revision = self.next_revision(&item.id);
        self.downloads.write().insert(item.id.clone(), item.clone());
        self.emit(CoreEvent::DownloadUpserted(Box::new(item)));
    }

    pub(crate) fn on_ytdlp_progress_update(
        &self,
        id: &DownloadId,
        prog: fluxa_media::YtDlpProgress,
        item_total: &std::sync::atomic::AtomicU64,
        item_for_upsert: &parking_lot::Mutex<DownloadItem>,
    ) {
        if self.is_cancelled_or_deleted(id) {
            return;
        }

        let mut emit_upsert = false;
        let cur = {
            let mut guard = item_for_upsert.lock();
            if prog.downloaded_bytes > 0 || guard.downloaded == 0 {
                guard.downloaded = prog.downloaded_bytes;
            }
            if let Some(total) = prog.total_bytes.filter(|&t| t > 0) {
                if guard.size != Some(total) {
                    guard.size = Some(total);
                }
                if item_total.load(std::sync::atomic::Ordering::Relaxed) == 0 {
                    item_total.store(total, std::sync::atomic::Ordering::Relaxed);
                    emit_upsert = true;
                }
            }
            guard.clone()
        };

        let _ = self.db.upsert_download(&cur, None);
        if emit_upsert {
            self.emit_upserted(cur.clone());
        }

        let total_for_diff = cur.size;

        let eta = prog.eta_secs.or_else(|| match (total_for_diff, prog.speed_bps) {
            (Some(total), spd) if spd > 0 && total > cur.downloaded => {
                Some((total - cur.downloaded) / spd)
            }
            _ => None,
        });

        self.batcher.record_diff(ProgressDiff {
            id: id.clone(),
            revision: self.next_revision(id),
            downloaded: cur.downloaded,
            size: total_for_diff,
            speed_bps: prog.speed_bps,
            eta_secs: eta,
            status: DownloadStatus::Downloading,
            error: None,
            segments: vec![fluxa_common::SegmentView {
                idx: 0,
                start: 0,
                end: total_for_diff.unwrap_or(cur.downloaded),
                downloaded: cur.downloaded,
                active: true,
                speed_bps: prog.speed_bps,
            }],
            upload_speed_bps: None,
            peers: None,
        });
    }

    pub fn set_clock(&self, clock: Arc<dyn crate::scheduler::Clock>) {
        *self.clock.write() = clock;
    }

    pub fn get_clock(&self) -> Arc<dyn crate::scheduler::Clock> {
        self.clock.read().clone()
    }

    pub fn set_power_controller(&self, pc: Arc<dyn PowerController>) {
        *self.power_controller.write() = pc;
    }

    pub fn get_power_controller(&self) -> Arc<dyn PowerController> {
        self.power_controller.read().clone()
    }

    pub fn start_finish_action_countdown(
        self: &Arc<Self>,
        action: FinishScheduleAction,
        seconds: u16,
    ) {
        if matches!(action, FinishScheduleAction::None) {
            return;
        }
        let handle = FinishCountdownHandle::new();
        *self.countdown_handle.lock() = Some(handle.clone());
        self.emit(CoreEvent::ScheduleCountdownStarted {
            action: action.clone(),
            seconds_remaining: seconds,
        });
        let mgr = Arc::clone(self);
        tokio::spawn(async move {
            let total_secs = seconds as u64;
            for _ in 0..total_secs {
                tokio::time::sleep(Duration::from_secs(1)).await;
                if handle.is_cancelled() {
                    return;
                }
            }
            if !handle.is_cancelled() {
                let pc = mgr.get_power_controller();
                let _ = pc.execute_finish_action(&action);
            }
        });
    }

    pub fn get_initial_state(&self) -> FluxaResult<InitialStateSnapshot> {
        let mut downloads = self.db.list_downloads()?;
        for d in &mut downloads {
            d.revision = self.get_revision(&d.id);
        }
        self.ui_ready.store(true, Ordering::SeqCst);
        let pending_captures = self.pending_captures.lock().drain(..).collect();
        Ok(InitialStateSnapshot {
            downloads,
            categories: self.db.list_categories()?,
            queues: self.db.list_queues()?,
            schedules: self.db.list_schedules()?,
            site_rules: self.db.list_site_rules()?,
            stats_daily: self.db.list_daily_stats()?,
            settings: self.db.load_settings()?,
            sniffed_media: self.sniffed_media.lock().iter().cloned().collect(),
            portable_mode: self.portable_mode,
            data_dir: self.data_dir.to_string_lossy().into_owned(),
            pending_captures,
        })
    }

    /// Applies any matching `SiteRule` for the target URL's domain (custom headers, UA, connection cap, default folder).
    /// Matches strictly on domain boundaries (`host == pattern || host.ends_with(".{pattern}")`).
    fn apply_site_rules(&self, req: &mut AddDownloadRequest) {
        let Ok(parsed) = url::Url::parse(&req.url) else {
            return;
        };
        let Some(host) = parsed.host_str() else {
            return;
        };
        let Ok(rules) = self.db.list_site_rules() else {
            return;
        };

        for rule in rules {
            if domain_matches_pattern(host, &rule.domain_pattern) {
                for (k, v) in rule.headers {
                    req.headers.entry(k).or_insert(v);
                }
                if req.max_connections.is_none() {
                    req.max_connections = rule.max_connections;
                }
                if req.user_agent.is_none() {
                    req.user_agent = rule.user_agent;
                }
                if req.proxy.is_none() {
                    req.proxy = rule.proxy;
                }
                if req.dir.is_none() {
                    req.dir = rule.default_dir;
                }
            }
        }
    }

    fn resolve_output_path_with_reserved(
        &self,
        dir: &std::path::Path,
        file_name: &str,
        policy: ConflictPolicy,
        exclude_id: Option<&str>,
    ) -> FluxaResult<PathBuf> {
        let sanitized = sanitize_windows_filename(file_name);
        let dir_norm = normalize_path_for_compare(dir);
        let reserved: HashSet<String> = self
            .downloads
            .read()
            .values()
            .filter(|d| {
                exclude_id.is_none_or(|eid| d.id != eid)
                    && matches!(
                        d.status,
                        DownloadStatus::Downloading
                            | DownloadStatus::Queued
                            | DownloadStatus::Probing
                            | DownloadStatus::Merging
                            | DownloadStatus::Verifying
                            | DownloadStatus::Retrying
                            | DownloadStatus::Paused
                    )
                    && normalize_path_for_compare(std::path::Path::new(&d.dir)) == dir_norm
            })
            .map(|d| d.file_name.to_ascii_lowercase())
            .collect();

        let is_taken = |cand_name: &str| {
            let p = dir.join(cand_name);
            p.exists() || reserved.contains(&cand_name.to_ascii_lowercase())
        };

        if !is_taken(&sanitized) {
            return Ok(dir.join(&sanitized));
        }

        match policy {
            ConflictPolicy::Overwrite => Ok(dir.join(&sanitized)),
            ConflictPolicy::Ask | ConflictPolicy::Skip => Err(FluxaError::FileConflict {
                path: dir.join(&sanitized).to_string_lossy().into_owned(),
            }),
            ConflictPolicy::Rename => {
                let (stem, ext) = match sanitized.rsplit_once('.') {
                    Some((s, e)) if !s.is_empty() => (s.to_string(), Some(e.to_string())),
                    _ => (sanitized.clone(), None),
                };
                for idx in 1..10_000u32 {
                    let numbered = match &ext {
                        Some(e) => format!("{stem} ({idx}).{e}"),
                        None => format!("{stem} ({idx})"),
                    };
                    if !is_taken(&numbered) {
                        return Ok(dir.join(numbered));
                    }
                }
                Err(FluxaError::FileConflict {
                    path: dir.join(&sanitized).to_string_lossy().into_owned(),
                })
            }
        }
    }

    pub async fn add_download(
        self: &Arc<Self>,
        mut req: AddDownloadRequest,
    ) -> FluxaResult<DownloadItem> {
        self.apply_site_rules(&mut req);
        let settings = self.db.load_settings()?;
        let categories = self.db.list_categories()?;

        let effective_proxy = req.proxy.as_ref().unwrap_or(&settings.proxy);
        let probe_opt = probe_url(
            &req.url,
            &req.headers,
            req.cookies.as_deref(),
            req.user_agent.as_deref(),
            req.referer.as_deref(),
            Some(effective_proxy),
        )
        .await
        .ok();

        let torrent_bytes_opt: Option<Vec<u8>> = if let Some(ref b64) = req.torrent_bytes_b64 {
            use base64::Engine;
            base64::engine::general_purpose::STANDARD.decode(b64.trim()).ok()
        } else if req.url.starts_with("data:") && req.url.contains(";base64,") {
            if let Some((_, b64)) = req.url.split_once(";base64,") {
                use base64::Engine;
                base64::engine::general_purpose::STANDARD.decode(b64.trim()).ok()
            } else {
                None
            }
        } else {
            None
        };

        let is_magnet = req.media_type.as_deref() == Some("magnet") || req.url.starts_with("magnet:");
        let is_torrent = torrent_bytes_opt.is_some() || req.media_type.as_deref() == Some("torrent") || req.url.ends_with(".torrent");

        let magnet_spec = if is_magnet {
            fluxa_torrent::parse_magnet_uri(&req.url).ok()
        } else {
            None
        };

        let torrent_meta = if let Some(ref bytes) = torrent_bytes_opt {
            fluxa_torrent::parse_torrent_bytes(bytes).ok()
        } else if is_torrent && std::path::Path::new(&req.url).exists() {
            fluxa_torrent::parse_torrent_file(std::path::Path::new(&req.url)).ok()
        } else {
            None
        };

        let is_custom_name_placeholder = match req.file_name.as_deref().map(str::trim) {
            None => true,
            Some("") => true,
            Some("magnet-download") => true,
            Some(s) if (is_torrent || is_magnet) && s.to_ascii_lowercase().ends_with(".torrent") => true,
            _ => false,
        };

        let file_name = if let Some(ref meta) = torrent_meta {
            if !is_custom_name_placeholder {
                let custom = req.file_name.as_ref().unwrap().trim();
                let stripped_custom = custom.strip_suffix(".torrent").unwrap_or(custom);
                let url_filename = filename_from_url(&req.url);
                let stripped_url = url_filename.strip_suffix(".torrent").unwrap_or(&url_filename);
                if stripped_custom.is_empty() || stripped_custom == meta.name || stripped_custom == stripped_url {
                    sanitize_windows_filename(&meta.name)
                } else {
                    custom.to_string()
                }
            } else {
                sanitize_windows_filename(&meta.name)
            }
        } else if let Some(ref spec) = magnet_spec {
            if !is_custom_name_placeholder {
                req.file_name.as_ref().unwrap().trim().to_string()
            } else if let Some(ref dn) = spec.display_name {
                let s = sanitize_windows_filename(dn);
                if !s.is_empty() {
                    s
                } else {
                    format!("torrent-{}", &spec.info_hash_hex[..8.min(spec.info_hash_hex.len())])
                }
            } else {
                format!("torrent-{}", &spec.info_hash_hex[..8.min(spec.info_hash_hex.len())])
            }
        } else if !is_custom_name_placeholder {
            req.file_name.as_ref().unwrap().trim().to_string()
        } else {
            probe_opt
                .as_ref()
                .map(|p| p.file_name.clone())
                .unwrap_or_else(|| filename_from_url(&req.url))
        };

        let ext = file_name
            .rsplit_once('.')
            .map(|(_, e)| e.to_ascii_lowercase())
            .unwrap_or_default();

        let category_id = req
            .category_id
            .clone()
            .unwrap_or_else(|| {
                if is_magnet || is_torrent {
                    categories
                        .iter()
                        .find(|c| c.id == "cat-torrents" || c.id == "torrents")
                        .map(|c| c.id.clone())
                        .unwrap_or_else(|| {
                            match_category_for_url_and_ext(&req.url, &ext, &categories)
                        })
                } else {
                    match_category_for_url_and_ext(&req.url, &ext, &categories)
                }
            });

        let dir = req.dir.clone().unwrap_or_else(|| {
            categories
                .iter()
                .find(|c| c.id == category_id)
                .map(|c| c.default_dir.clone())
                .unwrap_or_else(|| settings.default_download_dir.clone())
        });

        let effective_conflict_policy = req.conflict_policy.unwrap_or(settings.conflict_policy);
        let (final_file_name, conflict_needs_decision) = match self
            .resolve_output_path_with_reserved(
                std::path::Path::new(&dir),
                &file_name,
                effective_conflict_policy,
                None,
            ) {
            Ok(resolved_path) => {
                let name = resolved_path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or(&file_name)
                    .to_string();
                (name, None)
            }
            Err(FluxaError::FileConflict { path })
                if effective_conflict_policy == ConflictPolicy::Ask =>
            {
                (sanitize_windows_filename(&file_name), Some(path))
            }
            Err(e) => return Err(e),
        };

        let status = if conflict_needs_decision.is_some() {
            DownloadStatus::NeedsDecision
        } else {
            match req.start_mode {
                StartMode::StartNow => DownloadStatus::Downloading,
                StartMode::AddToQueue => DownloadStatus::Queued,
                StartMode::SaveForLater => DownloadStatus::Paused,
            }
        };

        let size = if let Some(ref meta) = torrent_meta {
            Some(meta.total_size)
        } else if let Some(ref spec) = magnet_spec {
            spec.exact_length.or(req.known_size)
        } else {
            probe_opt.as_ref().and_then(|p| p.size).or(req.known_size)
        };

        let download_id = Uuid::new_v4().to_string();
        let final_url = if let Some(ref bytes) = torrent_bytes_opt {
            let torrents_dir = self.data_dir.join("torrents");
            let _ = std::fs::create_dir_all(&torrents_dir);
            let saved_path = torrents_dir.join(format!("{download_id}.torrent"));
            let _ = std::fs::write(&saved_path, bytes);
            saved_path.to_string_lossy().to_string()
        } else if is_torrent && std::path::Path::new(&req.url).exists() {
            let torrents_dir = self.data_dir.join("torrents");
            let _ = std::fs::create_dir_all(&torrents_dir);
            let saved_path = torrents_dir.join(format!("{download_id}.torrent"));
            if let Ok(bytes) = std::fs::read(&req.url) {
                let _ = std::fs::write(&saved_path, bytes);
                saved_path.to_string_lossy().to_string()
            } else {
                req.url.clone()
            }
        } else {
            req.url.clone()
        };

        let item = DownloadItem {
            id: download_id,
            url: final_url,
            final_url: probe_opt.as_ref().map(|p| p.final_url.clone()),
            mirrors: req.mirrors.clone(),
            file_name: final_file_name,
            dir,
            size,
            downloaded: 0,
            status,
            kind: if is_magnet {
                DownloadKind::Magnet
            } else if is_torrent {
                DownloadKind::Torrent
            } else if req.media_type.as_deref() == Some("hls") {
                DownloadKind::Hls
            } else if req.media_type.as_deref() == Some("dash") {
                DownloadKind::Dash
            } else if req.media_type.as_deref() == Some("torrent") {
                DownloadKind::Torrent
            } else if req.media_type.as_deref() == Some("magnet") {
                DownloadKind::Magnet
            } else if req.media_type.as_deref() == Some("ftp") {
                DownloadKind::Ftp
            } else if req.media_type.as_deref() == Some("ytdlp") || req.media_format_id.is_some() {
                DownloadKind::YtDlp
            } else {
                probe_opt
                    .as_ref()
                    .map(|p| p.kind)
                    .unwrap_or_else(|| classify_download_kind(&req.url, None))
            },
            mode: probe_opt
                .as_ref()
                .map(|p| p.mode)
                .unwrap_or(StreamMode::Single),
            category_id,
            queue_id: req.queue_id.clone(),
            max_connections: req
                .max_connections
                .unwrap_or(settings.default_connections)
                .clamp(1, 32),
            speed_limit_bps: req.speed_limit_bps,
            speed_bps: 0,
            eta_secs: None,
            created_at: Utc::now().timestamp(),
            completed_at: None,
            referer: req.referer.clone(),
            user_agent: req.user_agent.clone(),
            headers: req.headers.clone(),
            etag: probe_opt.as_ref().and_then(|p| p.etag.clone()),
            last_modified: probe_opt.as_ref().and_then(|p| p.last_modified.clone()),
            checksum_algo: req.checksum_algo,
            expected_checksum: req.expected_checksum.clone(),
            computed_checksum: None,
            error: conflict_needs_decision.as_ref().map(|p| {
                format!("FILE_CONFLICT: File already exists at {p}. Rename, overwrite, or skip?")
            }),
            segments: Vec::new(),
            post_action: req.post_action.clone(),
            tags: req.tags.clone(),
            rating: 0,
            notes: req.notes.unwrap_or_default(),
            page_url: req.page_url.clone(),
            revision: 0,
            media_type: req.media_type,
            media_format_id: req.media_format_id,
            upload_speed_bps: None,
            peers: None,
        };

        let extras = DownloadExecutionExtras {
            proxy: req.proxy.clone(),
            auth: req.auth.clone(),
            ignore_tls_errors: req.ignore_tls_errors.unwrap_or(false),
            audio_only_format: req.audio_only_format.clone(),
            subtitle_langs: req.subtitle_langs.clone(),
            selected_file_indices: req.selected_file_indices.clone(),
            sequential_torrent: req.sequential_torrent,
        };

        self.unmark_cancelled_or_deleted(&item.id);
        self.batcher.unremove_download(&item.id);
        self.db.upsert_download(&item, req.cookies.as_deref())?;
        let _ = self.db.save_download_extras(&item.id, &extras);

        if conflict_needs_decision.is_some() {
            self.emit_upserted(item.clone());
            return Ok(item);
        }

        if req.start_mode == StartMode::StartNow {
            if let Some(ref qid) = item.queue_id {
                // Explicit StartNow clears stopped_queues for that queue
                self.set_queue_stopped(qid, false);
            }
            let reserved_worker = {
                let mut controls = self.active_controls.lock();
                let mut can_start = true;
                if let Some(ref qid) = item.queue_id {
                    if let Ok(queues) = self.db.list_queues() {
                        if let Some(q) = queues.into_iter().find(|q| &q.id == qid) {
                            let active_in_q = self
                                .db
                                .list_downloads_for_queue_fifo(qid)?
                                .iter()
                                .filter(|d| {
                                    d.id != item.id
                                        && (controls.get(&d.id).is_some_and(|w| !w.stopping)
                                            || (d.status == DownloadStatus::Downloading
                                                && !controls.contains_key(&d.id)))
                                })
                                .count();
                            if self.is_queue_stopped(qid) || active_in_q >= q.max_parallel as usize {
                                can_start = false;
                            }
                        }
                    }
                }
                if can_start && !controls.contains_key(&item.id) {
                    let gen = self
                        .next_worker_generation
                        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let ctrl = JobControlHandle::new();
                    controls.insert(
                        item.id.clone(),
                        ActiveWorker {
                            generation: gen,
                            ctrl: ctrl.clone(),
                            stopping: false,
                            relaunch_on_exit: false,
                            local_limiter: None,
                        },
                    );
                    Some((gen, ctrl))
                } else {
                    None
                }
            };

            if let Some((gen, ctrl)) = reserved_worker {
                self.emit_upserted(item.clone());
                let mgr = Arc::clone(self);
                let id_cloned = item.id.clone();
                tokio::spawn(async move {
                    let _ = mgr.execute_download_task(id_cloned, gen, ctrl).await;
                });
            } else {
                let mut queued_item = item.clone();
                queued_item.status = DownloadStatus::Queued;
                self.db.upsert_download(&queued_item, req.cookies.as_deref())?;
                self.emit_upserted(queued_item.clone());
                return Ok(queued_item);
            }
        } else {
            self.emit_upserted(item.clone());
        }

        Ok(item)
    }

    fn cleanup_worker_on_exit(self: &Arc<Self>, id: &DownloadId, gen: u64, pump_if_freed: bool) {
        let (was_authoritative, relaunch, active_remaining) = {
            let mut controls = self.active_controls.lock();
            if let Some(entry) = controls.get(id) {
                if entry.generation == gen {
                    let relaunch = entry.relaunch_on_exit;
                    controls.remove(id);
                    (true, relaunch, controls.len())
                } else {
                    (false, false, controls.len())
                }
            } else {
                (false, false, controls.len())
            }
        };

        if was_authoritative {
            if active_remaining == 0 && !relaunch {
                self.get_power_controller().set_prevent_sleep(false);
            }
            if relaunch {
                self.in_flight_tasks.lock().remove(id);
                self.spawn_download_worker(id.clone());
            } else if pump_if_freed {
                if let Ok(Some((Some(qid), _))) = self.db.get_download_queue_and_created_at(id) {
                    if !self.is_queue_stopped(&qid) {
                        self.pump_queue(&qid);
                    }
                }
            }
        }
    }

    pub fn spawn_download_worker(self: &Arc<Self>, id: DownloadId) -> bool {
        let (gen, ctrl) = {
            let mut controls = self.active_controls.lock();
            if controls.contains_key(&id) || self.is_cancelled_or_deleted(&id) {
                return false;
            }
            let gen = self
                .next_worker_generation
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let ctrl = JobControlHandle::new();
            controls.insert(
                id.clone(),
                ActiveWorker {
                    generation: gen,
                    ctrl: ctrl.clone(),
                    stopping: false,
                    relaunch_on_exit: false,
                    local_limiter: None,
                },
            );
            (gen, ctrl)
        };

        self.batcher.unremove_download(&id);
        let mgr = Arc::clone(self);
        tokio::spawn(async move {
            let _ = mgr.execute_download_task(id, gen, ctrl).await;
        });
        true
    }

    async fn execute_download_task(
        self: &Arc<Self>,
        id: DownloadId,
        gen: u64,
        ctrl: JobControlHandle,
    ) -> FluxaResult<()> {
        if !self.in_flight_tasks.lock().insert(id.clone()) {
            self.duplicate_worker_spawns.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            crate::log_error!("CRITICAL: Duplicate worker task spawned for id={}", id);
        }
        let _in_flight_guard = InFlightGuard {
            set: Arc::clone(&self.in_flight_tasks),
            id: id.clone(),
        };

        if self.is_cancelled_or_deleted(&id) || ctrl.is_cancelled() || ctrl.is_paused() {
            self.cleanup_worker_on_exit(&id, gen, true);
            return Ok(());
        }
        let settings = self.db.load_settings()?;
        let temp_dir = self.resolve_temp_dir(&settings);
        let _ = std::fs::create_dir_all(&temp_dir);
        if settings.prevent_sleep_while_downloading {
            self.get_power_controller().set_prevent_sleep(true);
        }

        let mut attempt = 0u8;

        loop {
            attempt += 1;
            if self.is_cancelled_or_deleted(&id) || ctrl.is_cancelled() || ctrl.is_paused() {
                self.cleanup_worker_on_exit(&id, gen, true);
                return Ok(());
            }

            let mut item = match self.db.get_download(&id)? {
                Some(it) => it,
                None => {
                    self.cleanup_worker_on_exit(&id, gen, true);
                    return Err(FluxaError::NotFound(id.clone()));
                }
            };

            if self.is_cancelled_or_deleted(&id) || ctrl.is_cancelled() || ctrl.is_paused() {
                self.cleanup_worker_on_exit(&id, gen, true);
                return Ok(());
            }

            if item.downloaded > 0 && !self.check_partial_file_exists(&item) {
                let err_msg = "PARTIAL_FILE_MISSING: Partial file was deleted from disk. Download again from the beginning?".to_string();
                item.status = DownloadStatus::Paused;
                item.error = Some(err_msg.clone());
                item.speed_bps = 0;
                item.eta_secs = None;
                {
                    let mut d_map = self.downloads.write();
                    if let Some(d) = d_map.get_mut(&id) {
                        d.status = DownloadStatus::Paused;
                        d.error = Some(err_msg.clone());
                        d.speed_bps = 0;
                        d.eta_secs = None;
                    }
                }
                self.safe_upsert_download(&item, None)?;
                self.emit_upserted(item.clone());
                self.batcher.record_diff(ProgressDiff {
                    id: id.clone(),
                    revision: self.next_revision(&id),
                    downloaded: item.downloaded,
                    size: item.size,
                    speed_bps: 0,
                    eta_secs: None,
                    status: DownloadStatus::Paused,
                    error: Some(err_msg.clone()),
                    segments: Vec::new(),
                    upload_speed_bps: None,
                    peers: None,
                });
                self.cleanup_worker_on_exit(&id, gen, true);
                return Err(FluxaError::Io(err_msg));
            }

            item.status = DownloadStatus::Downloading;
            item.error = None;
            self.safe_upsert_download(&item, None)?;
            self.emit_upserted(item.clone());

            let resolved_save_path = PathBuf::from(&item.dir).join(&item.file_name);
            let max_attempts = self.get_effective_max_network_retries();
            crate::log_info!(
                "Download starting (attempt {}/{}): id={}, name={}, url={}, resolved_path={}",
                attempt,
                max_attempts,
                item.id,
                item.file_name,
                fluxa_engine::redact_ftp_credentials(&item.url),
                resolved_save_path.display()
            );

            if self.is_cancelled_or_deleted(&id) || ctrl.is_cancelled() || ctrl.is_paused() {
                self.cleanup_worker_on_exit(&id, gen, true);
                return Ok(());
            }

            let extras = self.db.load_download_extras(&id).unwrap_or_default();
            let effective_proxy = extras.proxy.as_ref().unwrap_or(&settings.proxy);
            let ffmpeg_bin = fluxa_media::resolve_sidecar(
                "ffmpeg",
                settings.ffmpeg_path.as_deref(),
                &self.data_dir,
            );

            let local_limiter = TokenBucketLimiter::new(item.speed_limit_bps);
            {
                let mut controls = self.active_controls.lock();
                if let Some(worker) = controls.get_mut(&id) {
                    if worker.generation == gen {
                        worker.local_limiter = Some(local_limiter.clone());
                    }
                }
            }
            let queue_limiter = item
                .queue_id
                .as_deref()
                .map(|qid| self.get_or_create_queue_limiter(qid));
            let limiter = HierarchicalLimiter::with_queue_and_local(
                self.global_limiter.clone(),
                queue_limiter,
                local_limiter,
            );

            // Handle Metalink (.meta4 / .metalink) by resolving XML mirrors & checksum first
            if item.kind == DownloadKind::Metalink {
                let client = fluxa_engine::build_http_client(
                    Some(effective_proxy),
                    fluxa_engine::HttpClientOptions {
                        headers: Some(&item.headers),
                        user_agent: item.user_agent.as_deref(),
                        referer: item.referer.as_deref(),
                        ignore_tls_errors: extras.ignore_tls_errors,
                        ..fluxa_engine::HttpClientOptions::default()
                    },
                )?;
                let meta_res: FluxaResult<()> = async {
                    let resp = client
                        .get(&item.url)
                        .timeout(Duration::from_secs(30))
                        .send()
                        .await
                        .map_err(|e| FluxaError::Network(e.to_string()))?;
                    if !resp.status().is_success() {
                        return Err(FluxaError::HttpStatus {
                            status: resp.status().as_u16(),
                            message: "Failed to fetch Metalink descriptor".into(),
                        });
                    }
                    let bytes = resp
                        .bytes()
                        .await
                        .map_err(|e| FluxaError::Network(e.to_string()))?;
                    if bytes.len() > 5 * 1024 * 1024 {
                        return Err(FluxaError::SecurityViolation(
                            "Metalink descriptor exceeds 5 MiB limit".into(),
                        ));
                    }
                    let xml_text = String::from_utf8_lossy(&bytes);
                    let specs = parse_metalink_xml(&xml_text)?;
                    let first = specs.into_iter().next().ok_or_else(|| {
                        FluxaError::Protocol("Metalink contains no downloadable files".into())
                    })?;
                    let primary = first.urls[0].clone();
                    item.url = primary.clone();
                    item.final_url = Some(primary.clone());
                    item.mirrors = first.urls.into_iter().skip(1).collect();
                    let target_path = self.resolve_output_path_with_reserved(
                        std::path::Path::new(&item.dir),
                        &first.file_name,
                        settings.conflict_policy,
                        Some(&item.id),
                    )?;
                    if let Some(name) = target_path.file_name().and_then(|s| s.to_str()) {
                        item.file_name = name.to_string();
                    }
                    if let Some(sz) = first.size {
                        item.size = Some(sz);
                    }
                    if let Some((algo, hex_hash)) = first.checksum {
                        item.checksum_algo = Some(algo);
                        item.expected_checksum = Some(hex_hash);
                    }
                    item.kind = classify_download_kind(&primary, None);
                    item.mode = if item.size.is_some() {
                        StreamMode::Segmented
                    } else {
                        StreamMode::Single
                    };
                    self.safe_upsert_download(&item, None)?;
                    self.emit_upserted(item.clone());
                    Ok(())
                }
                .await;

                match meta_res {
                    Ok(()) => {
                        attempt = 0;
                        continue;
                    }
                    Err(e) => {
                        self.cleanup_worker_on_exit(&id, gen, false);
                        return self.finalize_item_after_run(item, Err(e)).await;
                    }
                }
            }

            let outcome_res = if item.kind == DownloadKind::Hls {
                let out_path = PathBuf::from(&item.dir).join(&item.file_name);
                let batcher = self.batcher.clone();
                let id_for_prog = id.clone();
                let mgr_hls = Arc::clone(self);
                let ctrl_hls = ctrl.clone();
                let cookies = self.db.load_decrypted_cookies(&id);
                let item_for_upsert = Arc::new(parking_lot::Mutex::new(item.clone()));
                let item_upsert_cb = Arc::clone(&item_for_upsert);
                let speed_tracker = Arc::new(parking_lot::Mutex::new(RollingSpeedTracker::new(
                    item.downloaded,
                )));

                let res = download_hls_stream_with_ffmpeg(
                    &item.url,
                    item.media_format_id.as_deref(),
                    &item.headers,
                    cookies.as_deref(),
                    Some(effective_proxy),
                    extras.ignore_tls_errors,
                    ffmpeg_bin.as_deref(),
                    &out_path,
                    &limiter,
                    {
                        let c = ctrl_hls.clone();
                        let m = mgr_hls.clone();
                        let cid = id.clone();
                        move || c.is_paused() || m.is_cancelled_or_deleted(&cid)
                    },
                    {
                        let c = ctrl_hls.clone();
                        let m = mgr_hls.clone();
                        let cid = id.clone();
                        move || c.is_cancelled() || m.is_cancelled_or_deleted(&cid)
                    },
                    move |bytes, done_segs, total_segs| {
                        if ctrl_hls.is_paused() || ctrl_hls.is_cancelled() {
                            return;
                        }
                        let est_total = if done_segs > 0 && total_segs > 0 {
                            Some(((bytes as u128 * total_segs as u128) / done_segs as u128) as u64)
                        } else {
                            None
                        };
                        let (speed_bps, eta_secs) =
                            speed_tracker.lock().update(bytes, est_total);
                        {
                            let mut u = item_upsert_cb.lock();
                            u.downloaded = bytes;
                            u.speed_bps = speed_bps;
                            u.eta_secs = eta_secs;
                            if let Some(et) = est_total {
                                u.size = Some(et);
                            }
                        }
                        {
                            let mut d_map = mgr_hls.downloads.write();
                            if let Some(d) = d_map.get_mut(&id_for_prog) {
                                d.downloaded = bytes;
                                d.speed_bps = speed_bps;
                                d.eta_secs = eta_secs;
                                if let Some(et) = est_total {
                                    d.size = Some(et);
                                }
                            }
                        }
                        batcher.record_diff(ProgressDiff {
                            id: id_for_prog.clone(),
                            revision: mgr_hls.next_revision(&id_for_prog),
                            downloaded: bytes,
                            size: est_total,
                            speed_bps,
                            eta_secs,
                            status: DownloadStatus::Downloading,
                            error: None,
                            segments: vec![fluxa_common::SegmentView {
                                idx: 0,
                                start: 0,
                                end: total_segs as u64,
                                downloaded: done_segs as u64,
                                active: true,
                                speed_bps,
                            }],
                            upload_speed_bps: None,
                            peers: None,
                        });
                    },
                )
                .await;

                match res {
                    Ok(total_bytes) => {
                        item.size = Some(total_bytes);
                        item.downloaded = total_bytes;
                        Ok((total_bytes, None))
                    }
                    Err(e) => {
                        let u = item_for_upsert.lock();
                        item.downloaded = u.downloaded;
                        item.size = u.size.or(item.size);
                        Err(e)
                    }
                }
            } else if item.kind == DownloadKind::Dash {
                let out_path = PathBuf::from(&item.dir).join(&item.file_name);
                let batcher = self.batcher.clone();
                let id_for_prog = id.clone();
                let mgr_dash = Arc::clone(self);
                let ctrl_dash = ctrl.clone();
                let cookies = self.db.load_decrypted_cookies(&id);
                let item_for_upsert = Arc::new(parking_lot::Mutex::new(item.clone()));
                let item_upsert_cb = Arc::clone(&item_for_upsert);
                let speed_tracker = Arc::new(parking_lot::Mutex::new(RollingSpeedTracker::new(
                    item.downloaded,
                )));

                let res = download_dash_stream_with_ffmpeg(
                    &item.url,
                    item.media_format_id.as_deref(),
                    &item.headers,
                    cookies.as_deref(),
                    Some(effective_proxy),
                    extras.ignore_tls_errors,
                    ffmpeg_bin.as_deref(),
                    &out_path,
                    &limiter,
                    {
                        let c = ctrl_dash.clone();
                        let m = mgr_dash.clone();
                        let cid = id.clone();
                        move || c.is_paused() || m.is_cancelled_or_deleted(&cid)
                    },
                    {
                        let c = ctrl_dash.clone();
                        let m = mgr_dash.clone();
                        let cid = id.clone();
                        move || c.is_cancelled() || m.is_cancelled_or_deleted(&cid)
                    },
                    move |bytes, done_segs, total_segs| {
                        if ctrl_dash.is_paused() || ctrl_dash.is_cancelled() {
                            return;
                        }
                        let est_total = if done_segs > 0 && total_segs > 0 {
                            Some(((bytes as u128 * total_segs as u128) / done_segs as u128) as u64)
                        } else {
                            None
                        };
                        let (speed_bps, eta_secs) =
                            speed_tracker.lock().update(bytes, est_total);
                        {
                            let mut u = item_upsert_cb.lock();
                            u.downloaded = bytes;
                            u.speed_bps = speed_bps;
                            u.eta_secs = eta_secs;
                            if let Some(et) = est_total {
                                u.size = Some(et);
                            }
                        }
                        {
                            let mut d_map = mgr_dash.downloads.write();
                            if let Some(d) = d_map.get_mut(&id_for_prog) {
                                d.downloaded = bytes;
                                d.speed_bps = speed_bps;
                                d.eta_secs = eta_secs;
                                if let Some(et) = est_total {
                                    d.size = Some(et);
                                }
                            }
                        }
                        batcher.record_diff(ProgressDiff {
                            id: id_for_prog.clone(),
                            revision: mgr_dash.next_revision(&id_for_prog),
                            downloaded: bytes,
                            size: est_total,
                            speed_bps,
                            eta_secs,
                            status: DownloadStatus::Downloading,
                            error: None,
                            segments: vec![fluxa_common::SegmentView {
                                idx: 0,
                                start: 0,
                                end: total_segs as u64,
                                downloaded: done_segs as u64,
                                active: true,
                                speed_bps,
                            }],
                            upload_speed_bps: None,
                            peers: None,
                        });
                    },
                )
                .await;

                match res {
                    Ok(total_bytes) => {
                        item.size = Some(total_bytes);
                        item.downloaded = total_bytes;
                        Ok((total_bytes, None))
                    }
                    Err(e) => {
                        let u = item_for_upsert.lock();
                        item.downloaded = u.downloaded;
                        item.size = u.size.or(item.size);
                        Err(e)
                    }
                }
            } else if item.kind == DownloadKind::Torrent || item.kind == DownloadKind::Magnet {
                let is_single_file_torrent = if item.kind == DownloadKind::Torrent {
                    if let Ok(meta) = fluxa_torrent::parse_torrent_file(std::path::Path::new(&item.url)) {
                        meta.files.len() == 1
                    } else {
                        false
                    }
                } else {
                    false
                };

                let out_dir = if is_single_file_torrent {
                    PathBuf::from(&item.dir)
                } else {
                    PathBuf::from(&item.dir).join(&item.file_name)
                };
                let _ = std::fs::create_dir_all(&out_dir);
                let batcher = self.batcher.clone();
                let id_for_prog = id.clone();
                let mgr_tor = Arc::clone(self);
                let ctrl_tor = ctrl.clone();
                let initial_downloaded = item.downloaded;
                let initial_size = item.size;
                let item_for_upsert = Arc::new(parking_lot::Mutex::new(item.clone()));
                let item_upsert_cb = Arc::clone(&item_for_upsert);
                let pending_resolved_name = Arc::new(parking_lot::Mutex::new(None::<String>));
                let pending_resolved_cb = Arc::clone(&pending_resolved_name);

                let res = fluxa_torrent::run_supervised_torrent_download_with_files(
                    &self.torrent_mgr,
                    &item.url,
                    &out_dir,
                    extras.selected_file_indices.clone(),
                    {
                        let c = ctrl_tor.clone();
                        let m = mgr_tor.clone();
                        let cid = id.clone();
                        move || c.is_paused() || m.is_cancelled_or_deleted(&cid)
                    },
                    {
                        let c = ctrl_tor.clone();
                        let m = mgr_tor.clone();
                        let cid = id.clone();
                        move || c.is_cancelled() || m.is_cancelled_or_deleted(&cid)
                    },
                    move |stats| {
                        if ctrl_tor.is_paused() || ctrl_tor.is_cancelled() {
                            return;
                        }
                        // Defer renaming magnet directory until completion so resume/OpenFolder
                        // never desyncs from the directory librqbit is actively writing into.
                        if let Some(ref r_name) = stats.resolved_name {
                            let clean = sanitize_windows_filename(r_name.trim());
                            if !clean.is_empty() {
                                *pending_resolved_cb.lock() = Some(clean);
                            }
                        }
                        let effective_downloaded = if stats.downloaded_bytes == 0 && initial_downloaded > 0 {
                            initial_downloaded
                        } else {
                            stats.downloaded_bytes
                        };
                        let effective_size = if stats.total_bytes > 0 {
                            Some(stats.total_bytes)
                        } else {
                            initial_size
                        };
                        {
                            let mut u = item_upsert_cb.lock();
                            u.downloaded = u.downloaded.max(effective_downloaded);
                            if let Some(s) = effective_size {
                                u.size = Some(u.size.unwrap_or(0).max(s));
                            }
                            u.upload_speed_bps = Some(stats.upload_speed_bps);
                            u.peers = Some(stats.peers);
                        }
                        {
                            let mut d_map = mgr_tor.downloads.write();
                            if let Some(d) = d_map.get_mut(&id_for_prog) {
                                d.downloaded = d.downloaded.max(effective_downloaded);
                                if let Some(s) = effective_size {
                                    d.size = Some(d.size.unwrap_or(0).max(s));
                                }
                                d.upload_speed_bps = Some(stats.upload_speed_bps);
                                d.peers = Some(stats.peers);
                            }
                        }
                        batcher.record_diff(ProgressDiff {
                            id: id_for_prog.clone(),
                            revision: mgr_tor.next_revision(&id_for_prog),
                            downloaded: effective_downloaded,
                            size: effective_size,
                            speed_bps: stats.speed_bps,
                            eta_secs: None,
                            status: if stats.finished {
                                DownloadStatus::Completed
                            } else {
                                DownloadStatus::Downloading
                            },
                            error: None,
                            segments: vec![],
                            upload_speed_bps: Some(stats.upload_speed_bps),
                            peers: Some(stats.peers),
                        });
                    },
                )
                .await;

                match res {
                    Ok(total_bytes) => {
                        let u = item_for_upsert.lock();
                        item.file_name = u.file_name.clone();
                        drop(u);
                        if !is_single_file_torrent
                            && (item.file_name.starts_with("torrent-")
                                || item.file_name == "magnet-download")
                        {
                            if let Some(clean) = pending_resolved_name.lock().take() {
                                if clean != item.file_name {
                                    if let Ok(target_dir) = resolve_output_path(
                                        std::path::Path::new(&item.dir),
                                        &clean,
                                        ConflictPolicy::Rename,
                                    ) {
                                        if std::fs::rename(&out_dir, &target_dir).is_ok() {
                                            if let Some(new_name) =
                                                target_dir.file_name().and_then(|s| s.to_str())
                                            {
                                                item.file_name = new_name.to_string();
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        item.size = Some(total_bytes);
                        item.downloaded = total_bytes;
                        item.status = DownloadStatus::Completed;
                        Ok((total_bytes, None))
                    }
                    Err(e) => {
                        let u = item_for_upsert.lock();
                        item.file_name = u.file_name.clone();
                        item.downloaded = if u.downloaded > 0 {
                            u.downloaded
                        } else {
                            initial_downloaded.max(item.downloaded)
                        };
                        item.size = u.size.or(initial_size).or(item.size);
                        item.upload_speed_bps = u.upload_speed_bps;
                        item.peers = u.peers;
                        Err(e)
                    }
                }
            } else if item.kind == DownloadKind::YtDlp
                || item.media_type.as_deref() == Some("ytdlp")
                || item.media_format_id.is_some()
            {
                match fluxa_media::resolve_sidecar("yt-dlp", settings.yt_dlp_path.as_deref(), &self.data_dir) {
                    None => Err(FluxaError::NotFound("yt-dlp not found — install yt-dlp or set its path in Settings -> Media Tools".into())),
                    Some(ytdlp_bin) => {
                        let cookies = self.db.load_decrypted_cookies(&id);
                        let id_for_prog = id.clone();
                        let mgr_ytdlp = Arc::clone(self);
                        let ctrl_ytdlp = ctrl.clone();
                        let item_total = Arc::new(std::sync::atomic::AtomicU64::new(item.size.unwrap_or(0)));
                        let item_for_upsert = Arc::new(parking_lot::Mutex::new(item.clone()));
                        let item_total_cb = Arc::clone(&item_total);
                        let item_upsert_cb = Arc::clone(&item_for_upsert);

                        let effective_rate = match (
                            item.speed_limit_bps,
                            self.global_limiter.limit(),
                        ) {
                            (Some(a), Some(b)) => Some(a.min(b)),
                            (Some(a), None) => Some(a),
                            (None, Some(b)) => Some(b),
                            (None, None) => None,
                        };
                        let ytdlp_extra = YtDlpExtraOptions {
                            proxy: Some(effective_proxy.clone()),
                            limit_rate_bps: effective_rate,
                            audio_only_format: extras.audio_only_format.clone(),
                            subtitle_langs: extras.subtitle_langs.clone(),
                            ignore_tls_errors: extras.ignore_tls_errors,
                        };

                        let res = fluxa_media::run_supervised_ytdlp_download_with_opts(
                            &ytdlp_bin,
                            ffmpeg_bin.as_deref(),
                            &item.url,
                            item.media_format_id.as_deref(),
                            std::path::Path::new(&item.dir),
                            &item.file_name,
                            cookies.as_deref(),
                            item.referer.as_deref(),
                            item.user_agent.as_deref(),
                            &ytdlp_extra,
                            {
                                let c = ctrl_ytdlp.clone();
                                let m = mgr_ytdlp.clone();
                                let cid = id.clone();
                                move || c.is_paused() || m.is_cancelled_or_deleted(&cid)
                            },
                            {
                                let c = ctrl_ytdlp.clone();
                                let m = mgr_ytdlp.clone();
                                let cid = id.clone();
                                move || c.is_cancelled() || m.is_cancelled_or_deleted(&cid)
                            },
                            move |prog| {
                                if ctrl_ytdlp.is_paused() || ctrl_ytdlp.is_cancelled() {
                                    return;
                                }
                                mgr_ytdlp.on_ytdlp_progress_update(&id_for_prog, prog, &item_total_cb, &item_upsert_cb);
                            },
                        ).await;

                        match res {
                            Ok((total_bytes, opt_final_path)) => {
                                if let Some(final_path) = opt_final_path {
                                    if let Some(new_name) = final_path.file_name().and_then(|s| s.to_str()) {
                                        item.file_name = new_name.to_string();
                                    }
                                    if let Some(new_dir) = final_path.parent().and_then(|p| p.to_str()) {
                                        item.dir = new_dir.to_string();
                                    }
                                }
                                item.size = Some(total_bytes);
                                Ok((total_bytes, None))
                            }
                            Err(e) => {
                                let u = item_for_upsert.lock();
                                item.downloaded = u.downloaded;
                                item.size = u.size.or(item.size);
                                Err(e)
                            }
                        }
                    }
                }
            } else if matches!(
                item.kind,
                DownloadKind::Ftp | DownloadKind::Ftps | DownloadKind::Sftp
            ) {
                let out_path = PathBuf::from(&item.dir).join(&item.file_name);
                let batcher = self.batcher.clone();
                let id_for_prog = id.clone();
                let mgr_ftp = Arc::clone(self);
                let ctrl_ftp = ctrl.clone();
                let ctrl_ftp_cb = ctrl.clone();
                let resume_offset = item.downloaded;
                let item_for_upsert = Arc::new(parking_lot::Mutex::new(item.clone()));
                let item_upsert_cb = Arc::clone(&item_for_upsert);
                let speed_tracker = Arc::new(parking_lot::Mutex::new(RollingSpeedTracker::new(
                    resume_offset,
                )));

                let temp_part = temp_dir.join(format!("{}.fluxa.part", id));
                let res = fluxa_engine::download_ftp_with_resume(
                    &item.url,
                    &out_path,
                    resume_offset,
                    &limiter,
                    Some(&ctrl_ftp),
                    Some(&temp_part),
                    move |bytes, total_size_opt| {
                        if ctrl_ftp_cb.is_paused() || ctrl_ftp_cb.is_cancelled() {
                            return;
                        }
                        let (speed_bps, eta_secs) =
                            speed_tracker.lock().update(bytes, total_size_opt);
                        {
                            let mut u = item_upsert_cb.lock();
                            u.downloaded = bytes;
                            u.speed_bps = speed_bps;
                            u.eta_secs = eta_secs;
                            if let Some(tot) = total_size_opt {
                                if u.size.is_none() || u.size == Some(0) {
                                    u.size = Some(tot);
                                }
                            }
                        }
                        {
                            let mut d_map = mgr_ftp.downloads.write();
                            if let Some(d) = d_map.get_mut(&id_for_prog) {
                                d.downloaded = bytes;
                                d.speed_bps = speed_bps;
                                d.eta_secs = eta_secs;
                                if let Some(tot) = total_size_opt {
                                    if d.size.is_none() || d.size == Some(0) {
                                        d.size = Some(tot);
                                    }
                                }
                            }
                        }
                        batcher.record_diff(ProgressDiff {
                            id: id_for_prog.clone(),
                            revision: mgr_ftp.next_revision(&id_for_prog),
                            downloaded: bytes,
                            size: total_size_opt,
                            speed_bps,
                            eta_secs,
                            status: DownloadStatus::Downloading,
                            error: None,
                            segments: vec![fluxa_common::SegmentView {
                                idx: 0,
                                start: 0,
                                end: total_size_opt.unwrap_or(bytes),
                                downloaded: bytes,
                                active: true,
                                speed_bps,
                            }],
                            upload_speed_bps: None,
                            peers: None,
                        });
                    },
                )
                .await;

                match res {
                    Ok(total_bytes) => {
                        item.size = Some(total_bytes);
                        item.downloaded = total_bytes;
                        Ok((total_bytes, None))
                    }
                    Err(e) => {
                        let u = item_for_upsert.lock();
                        item.downloaded = u.downloaded;
                        item.size = u.size.or(item.size);
                        Err(e)
                    }
                }
            } else {
                let existing_segs = self.db.load_segments(&id).ok().filter(|s| !s.is_empty());
                let cookies = self.db.load_decrypted_cookies(&id);

                let cfg = EngineJobConfig {
                    id: id.clone(),
                    url: item.final_url.clone().unwrap_or_else(|| item.url.clone()),
                    mirrors: item.mirrors.clone(),
                    output_dir: PathBuf::from(&item.dir),
                    file_name: item.file_name.clone(),
                    total_size: item.size,
                    mode: item.mode,
                    max_connections: item.max_connections,
                    headers: item.headers.clone(),
                    cookies,
                    referer: item.referer.clone(),
                    user_agent: item.user_agent.clone(),
                    auth: extras.auth.clone(),
                    proxy: Some(effective_proxy.clone()),
                    ignore_tls_errors: extras.ignore_tls_errors,
                    etag: item.etag.clone(),
                    last_modified: item.last_modified.clone(),
                    checksum_algo: item.checksum_algo,
                    expected_checksum: item.expected_checksum.clone(),
                    write_motw: settings.write_mark_of_the_web,
                    max_segment_retries: 5,
                    chunk_stall_timeout: *self.chunk_stall_timeout_override.read(),
                    temp_dir: Some(temp_dir.clone()),
                };

                let batcher = self.batcher.clone();
                let id_prog = id.clone();
                let total_size_opt = item.size;
                let db_persist = Arc::clone(&self.db);
                let id_persist = id.clone();
                let mgr_http = Arc::clone(self);
                let mgr_persist = Arc::clone(self);
                let ctrl_http = ctrl.clone();
                let rate_limiter = Arc::new(parking_lot::Mutex::new(ProgressLogRateLimiter::new()));
                let rate_limiter_cb = Arc::clone(&rate_limiter);

                let res = run_http_download_job(
                    cfg,
                    existing_segs,
                    limiter,
                    ctrl.clone(),
                    move |call_site, downloaded, speed_bps, segments| {
                        if ctrl_http.is_paused() || ctrl_http.is_cancelled() {
                            return;
                        }
                        use std::sync::atomic::Ordering;

                        match call_site {
                            "ticker" => {
                                TICKER_COUNT.fetch_add(1, Ordering::Relaxed);
                                if speed_bps == 0 {
                                    TICKER_ZERO.fetch_add(1, Ordering::Relaxed);
                                }
                            }
                            "sync_flushed_progress" => {
                                SYNC_COUNT.fetch_add(1, Ordering::Relaxed);
                                if speed_bps == 0 {
                                    SYNC_ZERO.fetch_add(1, Ordering::Relaxed);
                                }
                            }
                            "single_stream" => {
                                SINGLE_COUNT.fetch_add(1, Ordering::Relaxed);
                                if speed_bps == 0 {
                                    SINGLE_ZERO.fetch_add(1, Ordering::Relaxed);
                                }
                            }
                            _ => {}
                        }
                        TOTAL_PROGRESS_CALLS.fetch_add(1, Ordering::Relaxed);

                        let now = std::time::Instant::now();
                        if rate_limiter_cb.lock().should_log(speed_bps, now) {
                            crate::log_debug!(
                                "Download id={} progress: site={} speed_bps={} dl={}",
                                id_prog,
                                call_site,
                                speed_bps,
                                downloaded
                            );
                        }

                        let eta_secs = match (total_size_opt, speed_bps) {
                            (Some(total), spd) if spd > 0 && total > downloaded => {
                                Some((total - downloaded) / spd)
                            }
                            _ => None,
                        };
                        batcher.record_diff(ProgressDiff {
                            id: id_prog.clone(),
                            revision: mgr_http.next_revision(&id_prog),
                            downloaded,
                            size: total_size_opt,
                            speed_bps,
                            eta_secs,
                            status: DownloadStatus::Downloading,
                            error: None,
                            segments,
                            upload_speed_bps: None,
                            peers: None,
                        });
                    },
                    move |segs| {
                        if !mgr_persist.is_cancelled_or_deleted(&id_persist) {
                            let _ = db_persist.save_segments(&id_persist, segs);
                        }
                    },
                )
                .await;

                res.map(|o| (o.total_bytes, o.verified_checksum))
            };

            if let Ok(Some((queue_id, created_at))) = self.db.get_download_queue_and_created_at(&id)
            {
                item.queue_id = queue_id;
                item.created_at = created_at;
            }

            if self.is_cancelled_or_deleted(&id)
                || ctrl.is_cancelled()
                || (matches!(outcome_res, Err(FluxaError::Cancelled)) && !ctrl.is_paused())
            {
                self.batcher.remove_download(&id);
                self.cleanup_worker_on_exit(&id, gen, true);
                return Ok(());
            }

            if ctrl.is_paused() {
                if self.is_cancelled_or_deleted(&id) {
                    self.cleanup_worker_on_exit(&id, gen, true);
                    return Ok(());
                }
                let segs = self.db.load_segments(&id).unwrap_or_default();
                if !segs.is_empty() {
                    item.downloaded = segs.iter().map(|s| s.downloaded).sum();
                }
                let current_status = self
                    .db
                    .get_download(&id)
                    .ok()
                    .flatten()
                    .map(|d| d.status)
                    .unwrap_or(DownloadStatus::Paused);
                let target_status = if current_status == DownloadStatus::Queued {
                    DownloadStatus::Queued
                } else {
                    DownloadStatus::Paused
                };
                item.status = target_status;
                item.speed_bps = 0;
                item.eta_secs = None;
                self.safe_upsert_download(&item, None)?;
                self.emit_upserted(item.clone());
                let views: Vec<SegmentView> = if !segs.is_empty() {
                    segs.iter()
                        .map(|s| SegmentView {
                            idx: s.idx,
                            start: s.start,
                            end: s.end,
                            downloaded: s.downloaded,
                            active: false,
                            speed_bps: 0,
                        })
                        .collect()
                } else {
                    vec![fluxa_common::SegmentView {
                        idx: 0,
                        start: 0,
                        end: item.size.unwrap_or(item.downloaded),
                        downloaded: item.downloaded,
                        active: false,
                        speed_bps: 0,
                    }]
                };
                self.batcher.record_diff(ProgressDiff {
                    id: id.clone(),
                    revision: self.next_revision(&id),
                    downloaded: item.downloaded,
                    size: item.size,
                    speed_bps: 0,
                    eta_secs: None,
                    status: target_status,
                    error: None,
                    segments: views,
                    upload_speed_bps: None,
                    peers: None,
                });
                self.cleanup_worker_on_exit(&id, gen, true);
                return Ok(());
            }

            match outcome_res {
                Ok(data) => {
                    self.cleanup_worker_on_exit(&id, gen, false);
                    return self.finalize_item_after_run(item, Ok(data)).await;
                }
                Err(ref err) => {
                    if self.is_cancelled_or_deleted(&id) {
                        self.cleanup_worker_on_exit(&id, gen, true);
                        return Ok(());
                    }

                    let effective_max_retries = self.get_effective_max_network_retries();
                    let can_retry = err.is_transient_network_error()
                        && effective_max_retries > 0
                        && attempt < effective_max_retries;

                    if !can_retry {
                        // Non-retryable error (403, 410, cert error, etc.) OR attempts exhausted / limit lowered to 0!
                        self.cleanup_worker_on_exit(&id, gen, false);
                        return self.finalize_item_after_run(item, Err(err.clone())).await;
                    }

                    crate::log_warn!(
                        "Transient network error on download id={} (attempt {}/{}): {}. Auto-retrying...",
                        item.id,
                        attempt,
                        effective_max_retries,
                        err
                    );

                    let segs = self.db.load_segments(&id).unwrap_or_default();
                    if !segs.is_empty() {
                        item.downloaded = segs.iter().map(|s| s.downloaded).sum();
                    }
                    item.status = DownloadStatus::Retrying;
                    item.error = Some(format!(
                        "Retrying ({}/{}): {}",
                        attempt, effective_max_retries, err
                    ));
                    item.speed_bps = 0;
                    self.safe_upsert_download(&item, None)?;
                    self.emit_upserted(item.clone());
                    let views: Vec<SegmentView> = segs
                        .iter()
                        .map(|s| SegmentView {
                            idx: s.idx,
                            start: s.start,
                            end: s.end,
                            downloaded: s.downloaded,
                            active: false,
                            speed_bps: 0,
                        })
                        .collect();
                    self.batcher.record_diff(ProgressDiff {
                        id: id.clone(),
                        revision: self.next_revision(&id),
                        downloaded: item.downloaded,
                        size: item.size,
                        speed_bps: 0,
                        eta_secs: None,
                        status: DownloadStatus::Retrying,
                        error: item.error.clone(),
                        segments: views,
                        upload_speed_bps: None,
                        peers: None,
                    });

                    // Exponential backoff: 1s, 2s, 4s, 8s... capped at 30s
                    let base_ms = self.retry_backoff_base_ms.read().unwrap_or(1000);
                    let backoff_ms =
                        base_ms.saturating_mul(1u64 << (attempt - 1).min(5)).min(30_000);

                    crate::log_info!(
                        "Download id={} waiting {}ms before retry attempt {}/{}",
                        item.id,
                        backoff_ms,
                        attempt + 1,
                        effective_max_retries
                    );

                    let sleep_fut = tokio::time::sleep(Duration::from_millis(backoff_ms));
                    tokio::pin!(sleep_fut);

                    enum BackoffAbort {
                        Cancelled,
                        Paused,
                        LimitExceeded,
                    }

                    let abort_reason = loop {
                        tokio::select! {
                            _ = &mut sleep_fut => {
                                let cur_limit = self.get_effective_max_network_retries();
                                if cur_limit == 0 || attempt >= cur_limit {
                                    break Some(BackoffAbort::LimitExceeded);
                                }
                                break None;
                            }
                            _ = tokio::time::sleep(Duration::from_millis(50)) => {
                                if ctrl.is_cancelled() || self.is_cancelled_or_deleted(&id) {
                                    break Some(BackoffAbort::Cancelled);
                                }
                                if ctrl.is_paused() {
                                    break Some(BackoffAbort::Paused);
                                }
                                let cur_limit = self.get_effective_max_network_retries();
                                if cur_limit == 0 || attempt >= cur_limit {
                                    break Some(BackoffAbort::LimitExceeded);
                                }
                            }
                        }
                    };

                    match abort_reason {
                        Some(BackoffAbort::Cancelled) => {
                            self.batcher.remove_download(&id);
                            self.cleanup_worker_on_exit(&id, gen, true);
                            return Ok(());
                        }
                        Some(BackoffAbort::Paused) => {
                            if self.is_cancelled_or_deleted(&id) {
                                self.batcher.remove_download(&id);
                                self.cleanup_worker_on_exit(&id, gen, true);
                                return Ok(());
                            }
                            let segs = self.db.load_segments(&id).unwrap_or_default();
                            if !segs.is_empty() {
                                item.downloaded = segs.iter().map(|s| s.downloaded).sum();
                            }
                            let current_status = self
                                .db
                                .get_download(&id)
                                .ok()
                                .flatten()
                                .map(|d| d.status)
                                .unwrap_or(DownloadStatus::Paused);
                            item.status = if current_status == DownloadStatus::Queued {
                                DownloadStatus::Queued
                            } else {
                                DownloadStatus::Paused
                            };
                            item.error = None;
                            item.speed_bps = 0;
                            item.eta_secs = None;
                            self.safe_upsert_download(&item, None)?;
                            self.emit_upserted(item.clone());
                            self.batcher.record_diff(ProgressDiff {
                                id: id.clone(),
                                revision: self.next_revision(&id),
                                downloaded: item.downloaded,
                                size: item.size,
                                speed_bps: 0,
                                eta_secs: None,
                                status: item.status,
                                error: None,
                                segments: Vec::new(),
                                upload_speed_bps: None,
                                peers: None,
                            });
                            self.cleanup_worker_on_exit(&id, gen, true);
                            return Ok(());
                        }
                        Some(BackoffAbort::LimitExceeded) => {
                            self.cleanup_worker_on_exit(&id, gen, false);
                            return self.finalize_item_after_run(item, Err(err.clone())).await;
                        }
                        None => {
                            if ctrl.is_cancelled() || self.is_cancelled_or_deleted(&id) {
                                self.batcher.remove_download(&id);
                                self.cleanup_worker_on_exit(&id, gen, true);
                                return Ok(());
                            }
                            if ctrl.is_paused() {
                                if self.is_cancelled_or_deleted(&id) {
                                    self.batcher.remove_download(&id);
                                    self.cleanup_worker_on_exit(&id, gen, true);
                                    return Ok(());
                                }
                                let segs = self.db.load_segments(&id).unwrap_or_default();
                                if !segs.is_empty() {
                                    item.downloaded = segs.iter().map(|s| s.downloaded).sum();
                                }
                                let current_status = self
                                    .db
                                    .get_download(&id)
                                    .ok()
                                    .flatten()
                                    .map(|d| d.status)
                                    .unwrap_or(DownloadStatus::Paused);
                                item.status = if current_status == DownloadStatus::Queued {
                                    DownloadStatus::Queued
                                } else {
                                    DownloadStatus::Paused
                                };
                                item.error = None;
                                item.speed_bps = 0;
                                item.eta_secs = None;
                                self.safe_upsert_download(&item, None)?;
                                self.emit_upserted(item.clone());
                                self.batcher.record_diff(ProgressDiff {
                                    id: id.clone(),
                                    revision: self.next_revision(&id),
                                    downloaded: item.downloaded,
                                    size: item.size,
                                    speed_bps: 0,
                                    eta_secs: None,
                                    status: item.status,
                                    error: None,
                                    segments: Vec::new(),
                                    upload_speed_bps: None,
                                    peers: None,
                                });
                                self.cleanup_worker_on_exit(&id, gen, true);
                                return Ok(());
                            }
                        }
                    }
                }
            }
        }
    }

    async fn finalize_item_after_run(
        self: &Arc<Self>,
        mut item: DownloadItem,
        result: FluxaResult<(u64, Option<String>)>,
    ) -> FluxaResult<()> {
        if self.is_cancelled_or_deleted(&item.id) {
            return Ok(());
        }
        if let Ok(Some((queue_id, created_at))) =
            self.db.get_download_queue_and_created_at(&item.id)
        {
            item.queue_id = queue_id;
            item.created_at = created_at;
        }
        let settings = self.db.load_settings()?;

        match result {
            Ok((total_bytes, verified_hash)) => {
                crate::log_info!(
                    "Download completed: id={}, name={}, total_bytes={}, checksum={:?}",
                    item.id,
                    item.file_name,
                    total_bytes,
                    verified_hash
                );
                let final_path = PathBuf::from(&item.dir).join(&item.file_name);
                if settings.antivirus_enabled {
                    if let Err(av_err) =
                        run_antivirus_scan(&final_path, &settings.antivirus_command).await
                    {
                        crate::log_error!(
                            "Antivirus scan failed: id={}, name={}, error={av_err}",
                            item.id,
                            item.file_name
                        );
                        let _ = self.db.delete_segments(&item.id);
                        item.segments.clear();
                        item.downloaded = 0;
                        item.status = DownloadStatus::Failed;
                        item.error = Some(av_err.to_string());
                        item.speed_bps = 0;
                        item.eta_secs = None;
                        self.safe_upsert_download(&item, None)?;
                        self.emit_upserted(item.clone());
                        self.batcher.record_diff(ProgressDiff {
                            id: item.id.clone(),
                            revision: self.next_revision(&item.id),
                            downloaded: 0,
                            size: item.size,
                            speed_bps: 0,
                            eta_secs: None,
                            status: DownloadStatus::Failed,
                            error: item.error.clone(),
                            segments: Vec::new(),
                            upload_speed_bps: None,
                            peers: None,
                        });
                        if let Some(ref qid) = item.queue_id {
                            self.pump_queue(qid);
                        }
                        return Err(av_err);
                    }
                }

                if settings.write_mark_of_the_web && final_path.is_file() {
                    let motw_url = item.final_url.as_deref().unwrap_or(&item.url);
                    let _ = fluxa_engine::write_mark_of_the_web(
                        &final_path,
                        motw_url,
                        item.referer.as_deref(),
                    );
                }

                match execute_post_download_action(
                    &item.post_action,
                    &final_path,
                    &item.url,
                    &item.category_id,
                )
                .await
                {
                    Ok(new_path) => {
                        if settings.write_mark_of_the_web
                            && new_path != final_path
                            && new_path.is_file()
                        {
                            let motw_url = item.final_url.as_deref().unwrap_or(&item.url);
                            let _ = fluxa_engine::write_mark_of_the_web(
                                &new_path,
                                motw_url,
                                item.referer.as_deref(),
                            );
                        }
                        if let Some(new_name) = new_path.file_name().and_then(|s| s.to_str()) {
                            item.file_name = new_name.to_string();
                        }
                        if let Some(new_dir) = new_path.parent().and_then(|p| p.to_str()) {
                            item.dir = new_dir.to_string();
                        }
                    }
                    Err(e) => {
                        crate::log_error!(
                            "Post-download action failed for id={}: {e}",
                            item.id
                        );
                    }
                }

                item.downloaded = total_bytes;
                item.size = Some(total_bytes);
                item.status = DownloadStatus::Completed;
                item.completed_at = Some(Utc::now().timestamp());
                item.computed_checksum = verified_hash;
                item.speed_bps = 0;
                item.eta_secs = Some(0);
                self.safe_upsert_download(&item, None)?;

                let today = chrono::Local::now()
                    .date_naive()
                    .format("%Y-%m-%d")
                    .to_string();
                let _ = self.db.record_daily_stats(&today, total_bytes, 0, 1);

                self.emit_upserted(item.clone());
                self.batcher.record_diff(ProgressDiff {
                    id: item.id.clone(),
                    revision: self.next_revision(&item.id),
                    downloaded: item.downloaded,
                    size: item.size,
                    speed_bps: 0,
                    eta_secs: Some(0),
                    status: DownloadStatus::Completed,
                    error: None,
                    segments: Vec::new(),
                    upload_speed_bps: None,
                    peers: None,
                });
                if settings.toast_on_complete {
                    let ext = item
                        .file_name
                        .rsplit_once('.')
                        .map(|(_, e)| e.to_ascii_lowercase())
                        .unwrap_or_default();
                    let is_image = matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif");
                    self.emit(CoreEvent::DownloadCompletedToast {
                        id: item.id.clone(),
                        file_name: item.file_name.clone(),
                        dir: item.dir.clone(),
                        size: total_bytes,
                        is_image,
                    });
                }

                // If item belonged to a queue, start the next queued item in that queue!
                if let Some(ref qid) = item.queue_id {
                    self.pump_queue(qid);
                    self.check_queue_finish_action(qid);
                }
                Ok(())
            }
            Err(FluxaError::LinkExpired { status, .. })
            | Err(FluxaError::HttpStatus {
                status: status @ (403 | 410),
                ..
            }) => {
                crate::log_warn!(
                    "Download link expired: id={}, name={}, status={status}",
                    item.id,
                    item.file_name
                );
                item.status = DownloadStatus::LinkExpired;
                item.error = Some(format!(
                    "HTTP {status}: Link expired. Click Refresh Link to resume."
                ));
                item.speed_bps = 0;
                item.eta_secs = None;
                self.safe_upsert_download(&item, None)?;
                self.emit_upserted(item.clone());
                self.batcher.record_diff(ProgressDiff {
                    id: item.id.clone(),
                    revision: self.next_revision(&item.id),
                    downloaded: item.downloaded,
                    size: item.size,
                    speed_bps: 0,
                    eta_secs: None,
                    status: DownloadStatus::LinkExpired,
                    error: item.error.clone(),
                    segments: Vec::new(),
                    upload_speed_bps: None,
                    peers: None,
                });
                if let Some(ref qid) = item.queue_id {
                    self.pump_queue(qid);
                }
                Ok(())
            }
            Err(FluxaError::RemoteFileChanged { expected, actual }) => {
                crate::log_warn!(
                    "Download remote file changed: id={}, name={}, expected={expected}, actual={actual}",
                    item.id,
                    item.file_name
                );
                item.status = DownloadStatus::NeedsDecision;
                item.error = Some(format!(
                    "File changed on server (ETag {expected} -> {actual}). Restart or keep?"
                ));
                item.speed_bps = 0;
                item.eta_secs = None;
                self.safe_upsert_download(&item, None)?;
                self.emit_upserted(item.clone());
                self.batcher.record_diff(ProgressDiff {
                    id: item.id.clone(),
                    revision: self.next_revision(&item.id),
                    downloaded: item.downloaded,
                    size: item.size,
                    speed_bps: 0,
                    eta_secs: None,
                    status: DownloadStatus::NeedsDecision,
                    error: item.error.clone(),
                    segments: Vec::new(),
                    upload_speed_bps: None,
                    peers: None,
                });
                if let Some(ref qid) = item.queue_id {
                    self.pump_queue(qid);
                }
                Ok(())
            }
            Err(FluxaError::Cancelled) => {
                crate::log_info!(
                    "Download cancelled: id={}, name={}",
                    item.id,
                    item.file_name
                );
                if let Some(ref qid) = item.queue_id {
                    self.pump_queue(qid);
                }
                Ok(())
            }
            Err(err) => {
                crate::log_error!(
                    "Download job error: id={}, name={}, error={err}",
                    item.id,
                    item.file_name
                );
                if matches!(err, FluxaError::ChecksumMismatch { .. }) {
                    // Clear completed segments and partial artifact so Retry starts clean
                    let _ = self.db.delete_segments(&item.id);
                    self.cleanup_partial_artifacts(&item);
                    item.segments.clear();
                    item.downloaded = 0;
                }
                item.status = DownloadStatus::Failed;
                item.error = Some(err.to_string());
                item.speed_bps = 0;
                item.eta_secs = None;
                self.safe_upsert_download(&item, None)?;
                self.emit_upserted(item.clone());
                self.batcher.record_diff(ProgressDiff {
                    id: item.id.clone(),
                    revision: self.next_revision(&item.id),
                    downloaded: item.downloaded,
                    size: item.size,
                    speed_bps: 0,
                    eta_secs: None,
                    status: DownloadStatus::Failed,
                    error: item.error.clone(),
                    segments: Vec::new(),
                    upload_speed_bps: None,
                    peers: None,
                });
                if let Some(ref qid) = item.queue_id {
                    self.pump_queue(qid);
                }
                Err(err)
            }
        }
    }

    pub fn pump_queue(self: &Arc<Self>, queue_id: &str) {
        if self.is_queue_stopped(queue_id) {
            return;
        }
        let Ok(queues) = self.db.list_queues() else {
            return;
        };
        let Some(q) = queues.into_iter().find(|q| q.id == queue_id) else {
            return;
        };
        if let Some(ref sched_id) = q.schedule_id {
            if let Ok(schedules) = self.db.list_schedules() {
                if let Some(sched) = schedules.into_iter().find(|s| &s.id == sched_id) {
                    if sched.enabled && sched.stop_time.as_ref().is_some_and(|s| !s.trim().is_empty()) {
                        let clk = self.get_clock();
                        if !crate::scheduler::is_schedule_active(&sched, clk.as_ref()) {
                            return;
                        }
                    }
                }
            }
        }
        let Ok(all) = self.db.list_downloads_for_queue_fifo(queue_id) else {
            return;
        };

        let mut to_spawn = Vec::new();
        {
            let mut controls = self.active_controls.lock();
            let active_in_q = all
                .iter()
                .filter(|d| {
                    controls.get(&d.id).is_some_and(|w| !w.stopping || w.relaunch_on_exit)
                        || (d.status == DownloadStatus::Downloading
                            && !controls.contains_key(&d.id))
                })
                .count();

            let slots = (q.max_parallel as usize).saturating_sub(active_in_q);
            if slots == 0 {
                return;
            }

            let mut filled = 0;
            for mut d in all
                .into_iter()
                .filter(|d| d.status == DownloadStatus::Queued)
            {
                if filled >= slots {
                    break;
                }
                if let Some(worker) = controls.get_mut(&d.id) {
                    if worker.stopping {
                        worker.relaunch_on_exit = true;
                        d.status = DownloadStatus::Downloading;
                        let _ = self.db.upsert_download(&d, None);
                        self.emit_upserted(d.clone());
                        filled += 1;
                    }
                } else {
                    let gen = self
                        .next_worker_generation
                        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let ctrl = JobControlHandle::new();
                    controls.insert(
                        d.id.clone(),
                        ActiveWorker {
                            generation: gen,
                            ctrl: ctrl.clone(),
                            stopping: false,
                            relaunch_on_exit: false,
                            local_limiter: None,
                        },
                    );
                    d.status = DownloadStatus::Downloading;
                    let _ = self.db.upsert_download(&d, None);
                    self.emit_upserted(d.clone());
                    to_spawn.push((d.id, gen, ctrl));
                    filled += 1;
                }
            }
        }

        for (id, gen, ctrl) in to_spawn {
            let mgr = Arc::clone(self);
            tokio::spawn(async move {
                let _ = mgr.execute_download_task(id, gen, ctrl).await;
            });
        }
    }

    pub fn check_queue_finish_action(self: &Arc<Self>, queue_id: &str) {
        let Ok(queues) = self.db.list_queues() else {
            return;
        };
        let Some(q) = queues.into_iter().find(|q| q.id == queue_id) else {
            return;
        };

        let mut finish_action = FinishScheduleAction::None;
        if let Some(ref sched_id) = q.schedule_id {
            if let Ok(schedules) = self.db.list_schedules() {
                if let Some(sched) = schedules.into_iter().find(|s| &s.id == sched_id) {
                    if sched.enabled && !matches!(sched.action_on_finish, FinishScheduleAction::None)
                    {
                        finish_action = sched.action_on_finish;
                    }
                }
            }
        }
        if matches!(finish_action, FinishScheduleAction::None) {
            if let Ok(settings) = self.db.load_settings() {
                if !matches!(
                    settings.default_post_queue_action,
                    FinishScheduleAction::None
                ) {
                    finish_action = settings.default_post_queue_action;
                }
            }
        }
        if matches!(finish_action, FinishScheduleAction::None) {
            return;
        }

        let Ok(in_queue) = self.db.list_downloads_for_queue_fifo(queue_id) else {
            return;
        };
        if in_queue.is_empty() {
            return;
        }
        let active_ctrls = self.active_controls.lock();
        let remaining_in_queue = in_queue.iter().any(|d| {
            d.status == DownloadStatus::Queued
                || d.status == DownloadStatus::Downloading
                || d.status == DownloadStatus::Retrying
                || active_ctrls.contains_key(&d.id)
        });
        if !remaining_in_queue {
            let handle_guard = self.countdown_handle.lock();
            let already_active = handle_guard
                .as_ref()
                .is_some_and(|h| !h.is_cancelled());
            if !already_active {
                drop(handle_guard);
                self.start_finish_action_countdown(finish_action, 60);
            }
        }
    }

    pub fn pause_download(&self, id: &DownloadId) -> FluxaResult<()> {
        if self.is_cancelled_or_deleted(id) {
            return Ok(());
        }
        {
            let mut controls = self.active_controls.lock();
            if let Some(w) = controls.get_mut(id) {
                w.stopping = true;
                w.relaunch_on_exit = false;
                w.ctrl.pause();
            }
        }
        let in_memory = self.downloads.read().get(id).cloned();
        let db_item = self.db.get_download(id).ok().flatten();
        let mut item = match (in_memory, db_item) {
            (Some(mut mem), Some(db)) => {
                mem.downloaded = mem.downloaded.max(db.downloaded);
                mem.size = mem.size.or(db.size);
                mem
            }
            (Some(mem), None) => mem,
            (None, Some(db)) => db,
            (None, None) => return Ok(()),
        };

        if self.is_cancelled_or_deleted(id) {
            return Ok(());
        }
        let segs = self.db.load_segments(id).unwrap_or_default();
        if !segs.is_empty() {
            item.downloaded = segs.iter().map(|s| s.downloaded).sum();
        }
        item.status = DownloadStatus::Paused;
        item.speed_bps = 0;
        item.eta_secs = None;
        self.downloads.write().insert(id.clone(), item.clone());
        self.safe_upsert_download(&item, None)?;
        self.emit_upserted(item.clone());
        let views: Vec<SegmentView> = if !segs.is_empty() {
            segs.iter()
                .map(|s| SegmentView {
                    idx: s.idx,
                    start: s.start,
                    end: s.end,
                    downloaded: s.downloaded,
                    active: false,
                    speed_bps: 0,
                })
                .collect()
        } else {
            vec![fluxa_common::SegmentView {
                idx: 0,
                start: 0,
                end: item.size.unwrap_or(item.downloaded),
                downloaded: item.downloaded,
                active: false,
                speed_bps: 0,
            }]
        };
        self.batcher.record_diff(ProgressDiff {
            id: id.clone(),
            revision: self.next_revision(id),
            downloaded: item.downloaded,
            size: item.size,
            speed_bps: 0,
            eta_secs: None,
            status: DownloadStatus::Paused,
            error: None,
            segments: views,
            upload_speed_bps: None,
            peers: None,
        });
        Ok(())
    }

    pub fn requeue_download(&self, id: &DownloadId) -> FluxaResult<()> {
        if self.is_cancelled_or_deleted(id) {
            return Ok(());
        }
        {
            let mut controls = self.active_controls.lock();
            if let Some(w) = controls.get_mut(id) {
                w.stopping = true;
                w.relaunch_on_exit = false;
                w.ctrl.pause();
            }
        }
        let in_memory = self.downloads.read().get(id).cloned();
        let db_item = self.db.get_download(id).ok().flatten();
        let mut item = match (in_memory, db_item) {
            (Some(mut mem), Some(db)) => {
                mem.downloaded = mem.downloaded.max(db.downloaded);
                mem.size = mem.size.or(db.size);
                mem
            }
            (Some(mem), None) => mem,
            (None, Some(db)) => db,
            (None, None) => return Ok(()),
        };
            if self.is_cancelled_or_deleted(id) {
                return Ok(());
            }
            let segs = self.db.load_segments(id).unwrap_or_default();
            if !segs.is_empty() {
                item.downloaded = segs.iter().map(|s| s.downloaded).sum();
            }
            item.status = DownloadStatus::Queued;
            item.speed_bps = 0;
            item.eta_secs = None;
            self.safe_upsert_download(&item, None)?;
            self.emit_upserted(item.clone());
            let views: Vec<SegmentView> = if !segs.is_empty() {
                segs.iter()
                    .map(|s| SegmentView {
                        idx: s.idx,
                        start: s.start,
                        end: s.end,
                        downloaded: s.downloaded,
                        active: false,
                        speed_bps: 0,
                    })
                    .collect()
            } else {
                vec![fluxa_common::SegmentView {
                    idx: 0,
                    start: 0,
                    end: item.size.unwrap_or(item.downloaded),
                    downloaded: item.downloaded,
                    active: false,
                    speed_bps: 0,
                }]
            };
            self.batcher.record_diff(ProgressDiff {
                id: id.clone(),
                revision: self.next_revision(id),
                downloaded: item.downloaded,
                size: item.size,
                speed_bps: 0,
                eta_secs: None,
                status: DownloadStatus::Queued,
                error: None,
                segments: views,
                upload_speed_bps: None,
                peers: None,
            });
        Ok(())
    }

    pub fn resume_download(self: &Arc<Self>, id: &DownloadId) -> FluxaResult<()> {
        if self.is_cancelled_or_deleted(id) {
            return Ok(());
        }
        let Some(mut item) = self.db.get_download(id)? else {
            return Ok(());
        };

        if item.downloaded > 0 && !self.check_partial_file_exists(&item) {
            let err_msg = "PARTIAL_FILE_MISSING: Partial file was deleted from disk. Download again from the beginning?".to_string();
            item.status = DownloadStatus::Paused;
            item.error = Some(err_msg.clone());
            item.speed_bps = 0;
            item.eta_secs = None;
            {
                let mut d_map = self.downloads.write();
                if let Some(d) = d_map.get_mut(id) {
                    d.status = DownloadStatus::Paused;
                    d.error = Some(err_msg.clone());
                    d.speed_bps = 0;
                    d.eta_secs = None;
                }
            }
            self.safe_upsert_download(&item, None)?;
            self.emit_upserted(item.clone());
            self.batcher.record_diff(ProgressDiff {
                id: id.clone(),
                revision: self.next_revision(id),
                downloaded: item.downloaded,
                size: item.size,
                speed_bps: 0,
                eta_secs: None,
                status: DownloadStatus::Paused,
                error: Some(err_msg.clone()),
                segments: Vec::new(),
                upload_speed_bps: None,
                peers: None,
            });
            return Err(FluxaError::Io(err_msg));
        }

        let maybe_spawn = {
            let mut controls = self.active_controls.lock();
            if let Some(worker) = controls.get_mut(id) {
                if worker.stopping {
                    worker.relaunch_on_exit = true;
                }
                item.status = DownloadStatus::Downloading;
                self.safe_upsert_download(&item, None)?;
                self.emit_upserted(item);
                return Ok(());
            }

            if let Some(ref qid) = item.queue_id {
                let queues = self.db.list_queues()?;
                if let Some(q) = queues.into_iter().find(|q| &q.id == qid) {
                    let active_in_q = self
                        .db
                        .list_downloads_for_queue_fifo(qid)?
                        .iter()
                        .filter(|d| {
                            &d.id != id
                                && (controls.get(&d.id).is_some_and(|w| !w.stopping)
                                    || (d.status == DownloadStatus::Downloading
                                        && !controls.contains_key(&d.id)))
                        })
                        .count();

                    if self.is_queue_stopped(qid) || active_in_q >= q.max_parallel as usize {
                        item.status = DownloadStatus::Queued;
                        item.speed_bps = 0;
                        item.eta_secs = None;
                        self.safe_upsert_download(&item, None)?;
                        self.emit_upserted(item.clone());
                        self.batcher.record_diff(ProgressDiff {
                            id: id.clone(),
                            revision: self.next_revision(id),
                            downloaded: item.downloaded,
                            size: item.size,
                            speed_bps: 0,
                            eta_secs: None,
                            status: DownloadStatus::Queued,
                            error: None,
                            segments: Vec::new(),
                            upload_speed_bps: None,
                            peers: None,
                        });
                        return Ok(());
                    }
                }
            }

            let gen = self
                .next_worker_generation
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let ctrl = JobControlHandle::new();
            controls.insert(
                id.clone(),
                ActiveWorker {
                    generation: gen,
                    ctrl: ctrl.clone(),
                    stopping: false,
                    relaunch_on_exit: false,
                    local_limiter: None,
                },
            );
            item.status = DownloadStatus::Downloading;
            self.safe_upsert_download(&item, None)?;
            self.emit_upserted(item);
            Some((gen, ctrl))
        };

        if let Some((gen, ctrl)) = maybe_spawn {
            let mgr = Arc::clone(self);
            let id_cloned = id.clone();
            tokio::spawn(async move {
                let _ = mgr.execute_download_task(id_cloned, gen, ctrl).await;
            });
        }
        Ok(())
    }

    pub fn check_partial_file_exists(&self, item: &DownloadItem) -> bool {
        if item.downloaded == 0 {
            return true;
        }

        let final_path = if item.dir.is_empty() {
            PathBuf::from(&item.file_name)
        } else {
            PathBuf::from(&item.dir).join(&item.file_name)
        };
        if item.status == DownloadStatus::Completed && final_path.exists() {
            return true;
        }

        if item.kind == DownloadKind::Torrent || item.kind == DownloadKind::Magnet {
            if item.kind == DownloadKind::Torrent {
                if let Ok(meta) = fluxa_torrent::parse_torrent_file(std::path::Path::new(&item.url)) {
                    if meta.files.len() == 1 {
                        if final_path.exists() {
                            return true;
                        }
                        if !meta.name.is_empty()
                            && PathBuf::from(&item.dir).join(&meta.name).exists()
                        {
                            return true;
                        }
                        if let Some(first) = meta.files.first() {
                            if PathBuf::from(&item.dir).join(&first.path).exists() {
                                return true;
                            }
                        }
                        return false;
                    }
                }
            }

            let mut candidate_dirs = vec![final_path];
            if let Ok(spec) = fluxa_torrent::parse_magnet_uri(&item.url) {
                let hash8 = &spec.info_hash_hex[..8.min(spec.info_hash_hex.len())];
                candidate_dirs.push(PathBuf::from(&item.dir).join(format!("torrent-{hash8}")));
            }
            candidate_dirs.push(PathBuf::from(&item.dir).join("magnet-download"));

            for dir_cand in candidate_dirs {
                if dir_cand.is_dir() {
                    if let Ok(mut entries) = std::fs::read_dir(&dir_cand) {
                        if entries.next().is_some() {
                            return true;
                        }
                    }
                }
            }
            return false;
        }

        if item.kind == DownloadKind::Hls {
            let ts_temp = final_path.with_extension("fluxa-hls.ts");
            let meta_temp = final_path.with_extension("fluxa-hls.meta");
            return ts_temp.exists() && meta_temp.exists();
        }

        if item.kind == DownloadKind::Dash {
            let m4s_temp = final_path.with_extension("fluxa-dash-video.m4s");
            let meta_temp = final_path.with_extension("fluxa-dash.meta");
            return m4s_temp.exists() && meta_temp.exists();
        }

        let temp_dir = if let Ok(settings) = self.db.load_settings() {
            self.resolve_temp_dir(&settings)
        } else {
            self.data_dir.join("temp")
        };

        if item.kind == DownloadKind::YtDlp
            || item.media_type.as_deref() == Some("ytdlp")
            || item.media_format_id.is_some()
        {
            let stem = std::path::Path::new(&item.file_name)
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or(&item.file_name);
            let url_video_id = extract_ytdlp_url_id(&item.url);
            let is_generic_name = matches!(
                stem.to_ascii_lowercase().as_str(),
                "watch" | "download" | "video" | "index"
            );
            for search_dir in [std::path::Path::new(&item.dir), temp_dir.as_path()] {
                if search_dir.is_dir() {
                    if let Ok(entries) = std::fs::read_dir(search_dir) {
                        for entry in entries.flatten() {
                            let name = entry.file_name().to_string_lossy().to_string();
                            let is_partial = name.contains(".part") || name.ends_with(".ytdl");
                            if !is_partial {
                                continue;
                            }
                            let matches_prefix =
                                name.starts_with(&item.file_name) || name.starts_with(stem);
                            let matches_url_id = url_video_id
                                .as_deref()
                                .is_some_and(|vid| name.contains(vid));
                            if matches_prefix || (is_generic_name && matches_url_id) {
                                return true;
                            }
                        }
                    }
                }
            }
            return false;
        }

        let part_path = fluxa_engine::part_file_path(&final_path);
        if part_path.exists() {
            return true;
        }
        let temp_part_id = temp_dir.join(format!("{}.fluxa.part", item.id));
        let temp_part_id2 = temp_dir.join(format!("{}.fluxa-part", item.id));
        let temp_part_name = temp_dir.join(format!("{}.fluxa.part", item.file_name));
        let temp_part_name2 = temp_dir.join(format!("{}.fluxa-part", item.file_name));
        if temp_part_id.exists() || temp_part_id2.exists() || temp_part_name.exists() || temp_part_name2.exists() {
            return true;
        }

        false
    }

    pub fn resolve_temp_dir(&self, settings: &fluxa_common::AppSettings) -> PathBuf {
        let trimmed = settings.temp_dir.trim();
        if !trimmed.is_empty() {
            PathBuf::from(trimmed)
        } else {
            self.data_dir.join("temp")
        }
    }

    fn is_safe_single_filename(file_name: &str) -> bool {
        let trimmed = file_name.trim();
        if trimmed.is_empty() {
            return false;
        }
        let mut comps = std::path::Path::new(trimmed).components();
        matches!(comps.next(), Some(std::path::Component::Normal(_))) && comps.next().is_none()
    }

    /// Cancels an active worker and waits up to 3 seconds for it to drop file handles and exit.
    async fn stop_and_await_worker(&self, id: &DownloadId) {
        {
            let mut controls = self.active_controls.lock();
            if let Some(worker) = controls.get_mut(id) {
                worker.stopping = true;
                worker.relaunch_on_exit = false;
                worker.ctrl.cancel();
            }
        }
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
        while self.active_controls.lock().contains_key(id) && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }

    fn cleanup_partial_artifacts(&self, d: &DownloadItem) {
        let safe_name = Self::is_safe_single_filename(&d.file_name);
        if safe_name {
            let full = PathBuf::from(&d.dir).join(&d.file_name);
            let part = fluxa_engine::part_file_path(&full);
            let _ = std::fs::remove_file(part);
            let _ = std::fs::remove_file(full.with_extension("fluxa-hls.ts"));
            let _ = std::fs::remove_file(full.with_extension("fluxa-hls.meta"));
            let _ = std::fs::remove_file(full.with_extension("fluxa-dash.meta"));
            let _ = std::fs::remove_file(full.with_extension("fluxa-dash-video.m4s"));
            let _ = std::fs::remove_file(full.with_extension("fluxa-dash-audio.m4s"));

            if d.kind == DownloadKind::YtDlp
                || d.media_type.as_deref() == Some("ytdlp")
                || d.media_format_id.is_some()
            {
                let stem = std::path::Path::new(&d.file_name)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&d.file_name);
                let url_video_id = extract_ytdlp_url_id(&d.url);
                let is_generic_name = matches!(
                    stem.to_ascii_lowercase().as_str(),
                    "watch" | "download" | "video" | "index"
                );
                let dir = std::path::Path::new(&d.dir);
                if dir.is_dir() {
                    if let Ok(entries) = std::fs::read_dir(dir) {
                        for entry in entries.flatten() {
                            let name = entry.file_name().to_string_lossy().to_string();
                            let is_partial = name.contains(".part") || name.ends_with(".ytdl");
                            if !is_partial {
                                continue;
                            }
                            let matches_prefix =
                                name.starts_with(&d.file_name) || name.starts_with(stem);
                            let matches_url_id = url_video_id
                                .as_deref()
                                .is_some_and(|vid| name.contains(vid));
                            if matches_prefix || (is_generic_name && matches_url_id) {
                                let _ = std::fs::remove_file(entry.path());
                            }
                        }
                    }
                }
            }
        }

        if let Ok(settings) = self.db.load_settings() {
            let temp_dir = self.resolve_temp_dir(&settings);
            let _ = std::fs::remove_file(temp_dir.join(format!("{}.fluxa.part", d.id)));
            let _ = std::fs::remove_file(temp_dir.join(format!("{}.fluxa-part", d.id)));
            if safe_name {
                let _ = std::fs::remove_file(temp_dir.join(format!("{}.fluxa.part", d.file_name)));
                let _ = std::fs::remove_file(temp_dir.join(format!("{}.fluxa-part", d.file_name)));
                let _ = std::fs::remove_file(temp_dir.join(format!("{}.fluxa-hls.ts", d.file_name)));
                let _ = std::fs::remove_file(temp_dir.join(format!("{}.fluxa-hls.meta", d.file_name)));
                let _ = std::fs::remove_file(temp_dir.join(format!("{}.fluxa-dash-video.m4s", d.file_name)));
                let _ = std::fs::remove_file(temp_dir.join(format!("{}.fluxa-dash.meta", d.file_name)));
            }
        }
    }

    pub async fn restart_download(self: &Arc<Self>, id: &DownloadId) -> FluxaResult<()> {
        self.stop_and_await_worker(id).await;

        let mut item = match self.db.get_download(id)? {
            Some(it) => it,
            None => return Err(FluxaError::NotFound(id.clone())),
        };

        if item.kind == DownloadKind::Torrent || item.kind == DownloadKind::Magnet {
            if let Ok(spec) = fluxa_torrent::parse_magnet_uri(&item.url) {
                let _ = self.torrent_mgr.delete_torrent_by_hash(&spec.info_hash_hex, true).await;
            } else if std::path::Path::new(&item.url).exists() {
                if let Ok(meta) = fluxa_torrent::parse_torrent_file(std::path::Path::new(&item.url)) {
                    let _ = self.torrent_mgr.delete_torrent_by_hash(&meta.info_hash_hex, true).await;
                }
            }
            if Self::is_safe_single_filename(&item.file_name) {
                let dir_path = PathBuf::from(&item.dir);
                let target = dir_path.join(&item.file_name);
                if target != dir_path && target.parent() == Some(dir_path.as_path()) {
                    if let Err(e) = std::fs::remove_dir_all(&target) {
                        if e.kind() != std::io::ErrorKind::NotFound {
                            let _ = std::fs::remove_file(&target);
                        }
                    }
                }
            }
        } else {
            self.cleanup_partial_artifacts(&item);
        }

        let _ = self.db.delete_segments(id);

        item.downloaded = 0;
        item.error = None;
        item.status = DownloadStatus::Queued;
        item.speed_bps = 0;
        item.eta_secs = None;
        item.segments = Vec::new();
        item.upload_speed_bps = None;
        item.peers = None;

        {
            let mut d_map = self.downloads.write();
            if let Some(d) = d_map.get_mut(id) {
                d.downloaded = 0;
                d.error = None;
                d.status = DownloadStatus::Queued;
                d.speed_bps = 0;
                d.eta_secs = None;
                d.segments = Vec::new();
                d.upload_speed_bps = None;
                d.peers = None;
            }
        }

        self.safe_upsert_download(&item, None)?;
        self.batcher.unremove_download(id);
        self.emit_upserted(item.clone());
        self.batcher.record_diff(ProgressDiff {
            id: id.clone(),
            revision: self.next_revision(id),
            downloaded: 0,
            size: item.size,
            speed_bps: 0,
            eta_secs: None,
            status: DownloadStatus::Queued,
            error: None,
            segments: Vec::new(),
            upload_speed_bps: None,
            peers: None,
        });

        self.resume_download(id)?;
        Ok(())
    }

    pub async fn delete_download(&self, id: &DownloadId, delete_file_on_disk: bool) -> FluxaResult<()> {
        self.mark_cancelled_or_deleted(id);
        self.stop_and_await_worker(id).await;
        self.batcher.remove_download(id);
        if let Some(d) = self.db.get_download(id)? {
            let safe_name = Self::is_safe_single_filename(&d.file_name);
            let dir_path = PathBuf::from(&d.dir);
            if d.kind == DownloadKind::Torrent || d.kind == DownloadKind::Magnet {
                if let Ok(spec) = fluxa_torrent::parse_magnet_uri(&d.url) {
                    let _ = self.torrent_mgr.delete_torrent_by_hash(&spec.info_hash_hex, delete_file_on_disk).await;
                } else if std::path::Path::new(&d.url).exists() {
                    if let Ok(meta) = fluxa_torrent::parse_torrent_file(std::path::Path::new(&d.url)) {
                        let _ = self.torrent_mgr.delete_torrent_by_hash(&meta.info_hash_hex, delete_file_on_disk).await;
                    }
                }
                if delete_file_on_disk && safe_name {
                    let subfolder = dir_path.join(&d.file_name);
                    if subfolder != dir_path && subfolder.parent() == Some(dir_path.as_path()) {
                        if let Err(e) = std::fs::remove_dir_all(&subfolder) {
                            if e.kind() != std::io::ErrorKind::NotFound {
                                let _ = std::fs::remove_file(&subfolder);
                            }
                        }
                    }
                }
                // Always clean up internal cached .torrent metadata copy
                let _ = std::fs::remove_file(
                    self.data_dir.join("torrents").join(format!("{id}.torrent")),
                );
            } else {
                self.cleanup_partial_artifacts(&d);
                if delete_file_on_disk && safe_name {
                    let full = dir_path.join(&d.file_name);
                    if full != dir_path && full.parent() == Some(dir_path.as_path()) && full.is_file() {
                        let _ = std::fs::remove_file(&full);
                    }
                }
            }
        }
        self.downloads.write().remove(id);
        self.db.delete_download(id)?;
        self.emit(CoreEvent::DownloadRemoved { id: id.clone() });
        Ok(())
    }

    /// Executes any `CoreCommand` sent by the UI and returns a JSON-serializable response.
    pub async fn handle_command(
        self: &Arc<Self>,
        cmd: CoreCommand,
    ) -> FluxaResult<serde_json::Value> {
        match cmd {
            CoreCommand::GetInitialState => {
                let snap = self.get_initial_state()?;
                Ok(serde_json::to_value(snap).unwrap())
            }
            CoreCommand::ProbeUrl {
                url,
                headers,
                cookies,
            } => {
                let settings = self.db.load_settings()?;
                let mut res = probe_url(
                    &url,
                    &headers,
                    cookies.as_deref(),
                    None,
                    None,
                    Some(&settings.proxy),
                )
                .await?;
                let cats = self.db.list_categories()?;
                let ext = res
                    .file_name
                    .rsplit_once('.')
                    .map(|(_, e)| e.to_ascii_lowercase())
                    .unwrap_or_default();
                res.suggested_category_id = match_category_for_url_and_ext(&url, &ext, &cats);
                res.suggested_dir = cats
                    .iter()
                    .find(|c| c.id == res.suggested_category_id)
                    .map(|c| c.default_dir.clone())
                    .unwrap_or_default();
                // Duplicate detection (Blueprint §5)
                if let Ok(existing) = self.db.list_downloads() {
                    res.is_duplicate_of = existing
                        .into_iter()
                        .find(|d| d.url == url || d.file_name.eq_ignore_ascii_case(&res.file_name))
                        .map(|d| d.id);
                }
                Ok(serde_json::to_value(res).unwrap())
            }
            CoreCommand::AddDownload(req) => {
                let item = self.add_download(*req).await?;
                Ok(serde_json::to_value(item).unwrap())
            }
            CoreCommand::AddBatch { requests } => {
                let mut added = Vec::new();
                for r in requests {
                    if let Ok(item) = self.add_download(r).await {
                        added.push(item);
                    }
                }
                Ok(serde_json::to_value(added).unwrap())
            }
            CoreCommand::PauseDownload { id } => {
                self.pause_download(&id)?;
                Ok(serde_json::json!({ "ok": true }))
            }
            CoreCommand::ResumeDownload { id } => {
                self.resume_download(&id)?;
                Ok(serde_json::json!({ "ok": true }))
            }
            CoreCommand::PauseAll => {
                if let Ok(queues) = self.db.list_queues() {
                    for q in queues {
                        self.set_queue_stopped(&q.id, true);
                    }
                }
                {
                    let mut controls = self.active_controls.lock();
                    for worker in controls.values_mut() {
                        worker.stopping = true;
                        worker.relaunch_on_exit = false;
                        worker.ctrl.pause();
                    }
                }
                if let Ok(all) = self.db.list_downloads() {
                    for mut d in all {
                        if d.status == DownloadStatus::Downloading
                            || d.status == DownloadStatus::Retrying
                        {
                            d.status = DownloadStatus::Paused;
                            d.speed_bps = 0;
                            d.eta_secs = None;
                            let _ = self.safe_upsert_download(&d, None);
                            self.emit_upserted(d.clone());
                            self.batcher.record_diff(ProgressDiff {
                                id: d.id.clone(),
                                revision: self.next_revision(&d.id),
                                downloaded: d.downloaded,
                                size: d.size,
                                speed_bps: 0,
                                eta_secs: None,
                                status: DownloadStatus::Paused,
                                error: None,
                                segments: Vec::new(),
                                upload_speed_bps: None,
                                peers: None,
                            });
                        }
                    }
                }
                Ok(serde_json::json!({ "ok": true }))
            }
            CoreCommand::ResumeAll => {
                let queues = self.db.list_queues().unwrap_or_default();
                let all = self.db.list_downloads()?;

                let mut to_spawn = Vec::new();
                {
                    let mut controls = self.active_controls.lock();
                    let mut queue_slots: BTreeMap<String, usize> = BTreeMap::new();
                    for q in &queues {
                        self.set_queue_stopped(&q.id, false);
                        let active_in_q = all
                            .iter()
                            .filter(|d| {
                                d.queue_id.as_deref() == Some(&q.id)
                                    && (controls
                                        .get(&d.id)
                                        .is_some_and(|w| !w.stopping || w.relaunch_on_exit)
                                        || (d.status == DownloadStatus::Downloading
                                            && !controls.contains_key(&d.id)))
                            })
                            .count();
                        let slots = (q.max_parallel as usize).saturating_sub(active_in_q);
                        queue_slots.insert(q.id.clone(), slots);
                    }

                    for mut d in all {
                        if d.status != DownloadStatus::Paused && d.status != DownloadStatus::Queued {
                            continue;
                        }

                        if let Some(ref qid) = d.queue_id {
                            let slots = queue_slots.entry(qid.clone()).or_insert(0);
                            if *slots > 0 {
                                if let Some(worker) = controls.get_mut(&d.id) {
                                    if worker.stopping {
                                        *slots -= 1;
                                        worker.relaunch_on_exit = true;
                                        d.status = DownloadStatus::Downloading;
                                        let _ = self.safe_upsert_download(&d, None);
                                        self.emit_upserted(d.clone());
                                    }
                                } else {
                                    *slots -= 1;
                                    let gen = self
                                        .next_worker_generation
                                        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                                    let ctrl = JobControlHandle::new();
                                    controls.insert(
                                        d.id.clone(),
                                        ActiveWorker {
                                            generation: gen,
                                            ctrl: ctrl.clone(),
                                            stopping: false,
                                            relaunch_on_exit: false,
                                            local_limiter: None,
                                        },
                                    );
                                    d.status = DownloadStatus::Downloading;
                                    let _ = self.safe_upsert_download(&d, None);
                                    self.emit_upserted(d.clone());
                                    to_spawn.push((d.id, gen, ctrl));
                                }
                            } else if d.status == DownloadStatus::Paused {
                                d.status = DownloadStatus::Queued;
                                d.speed_bps = 0;
                                d.eta_secs = None;
                                let _ = self.safe_upsert_download(&d, None);
                                self.emit_upserted(d.clone());
                            }
                        } else if let Some(worker) = controls.get_mut(&d.id) {
                            if worker.stopping {
                                worker.relaunch_on_exit = true;
                                d.status = DownloadStatus::Downloading;
                                let _ = self.safe_upsert_download(&d, None);
                                self.emit_upserted(d.clone());
                            }
                        } else {
                            let gen = self
                                .next_worker_generation
                                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                            let ctrl = JobControlHandle::new();
                            controls.insert(
                                d.id.clone(),
                                ActiveWorker {
                                    generation: gen,
                                    ctrl: ctrl.clone(),
                                    stopping: false,
                                    relaunch_on_exit: false,
                                    local_limiter: None,
                                },
                            );
                            d.status = DownloadStatus::Downloading;
                            let _ = self.safe_upsert_download(&d, None);
                            self.emit_upserted(d.clone());
                            to_spawn.push((d.id, gen, ctrl));
                        }
                    }
                }

                for (id, gen, ctrl) in to_spawn {
                    let mgr = Arc::clone(self);
                    tokio::spawn(async move {
                        let _ = mgr.execute_download_task(id, gen, ctrl).await;
                    });
                }
                Ok(serde_json::json!({ "ok": true }))
            }
            CoreCommand::CancelDownload {
                id,
                delete_partial_file,
            } => {
                self.mark_cancelled_or_deleted(&id);
                self.stop_and_await_worker(&id).await;
                self.batcher.remove_download(&id);
                if let Some(d) = self.db.get_download(&id)? {
                    if d.kind == DownloadKind::Torrent || d.kind == DownloadKind::Magnet {
                        if let Ok(spec) = fluxa_torrent::parse_magnet_uri(&d.url) {
                            let _ = self.torrent_mgr.delete_torrent_by_hash(&spec.info_hash_hex, delete_partial_file).await;
                        } else if std::path::Path::new(&d.url).exists() {
                            if let Ok(meta) = fluxa_torrent::parse_torrent_file(std::path::Path::new(&d.url)) {
                                let _ = self.torrent_mgr.delete_torrent_by_hash(&meta.info_hash_hex, delete_partial_file).await;
                            }
                        }
                        if delete_partial_file && Self::is_safe_single_filename(&d.file_name) {
                            let dir_path = PathBuf::from(&d.dir);
                            let subfolder = dir_path.join(&d.file_name);
                            if subfolder != dir_path && subfolder.parent() == Some(dir_path.as_path()) {
                                if let Err(e) = std::fs::remove_dir_all(&subfolder) {
                                    if e.kind() != std::io::ErrorKind::NotFound {
                                        let _ = std::fs::remove_file(&subfolder);
                                    }
                                }
                            }
                        }
                        let _ = std::fs::remove_file(
                            self.data_dir.join("torrents").join(format!("{id}.torrent")),
                        );
                    } else if delete_partial_file {
                        self.cleanup_partial_artifacts(&d);
                    }
                }
                self.downloads.write().remove(&id);
                self.db.delete_download(&id)?;
                self.emit(CoreEvent::DownloadRemoved { id });
                Ok(serde_json::json!({ "ok": true }))
            }
            CoreCommand::DeleteDownload {
                id,
                delete_file_on_disk,
            } => {
                self.delete_download(&id, delete_file_on_disk).await?;
                Ok(serde_json::json!({ "ok": true }))
            }
            CoreCommand::RetryDownload { id } => {
                if let Some(item) = self.db.get_download(&id)? {
                    let segs = self.db.load_segments(&id).unwrap_or_default();
                    let all_segs_done =
                        !segs.is_empty() && segs.iter().all(|s| s.is_complete());
                    if all_segs_done
                        || (item.downloaded > 0 && !self.check_partial_file_exists(&item))
                    {
                        self.restart_download(&id).await?;
                    } else {
                        self.resume_download(&id)?;
                    }
                } else {
                    self.spawn_download_worker(id);
                }
                Ok(serde_json::json!({ "ok": true }))
            }
            CoreCommand::RestartDownload { id } => {
                self.restart_download(&id).await?;
                Ok(serde_json::json!({ "ok": true }))
            }
            CoreCommand::RefreshExpiredLink {
                id,
                new_url,
                cookies,
                headers,
            } => {
                if let Some(mut item) = self.db.get_download(&id)? {
                    item.url = new_url.clone();
                    item.final_url = Some(new_url);
                    for (k, v) in headers {
                        item.headers.insert(k, v);
                    }
                    item.error = None;
                    self.safe_upsert_download(&item, cookies.as_deref())?;
                    self.emit_upserted(item);
                    self.resume_download(&id)?;
                }
                Ok(serde_json::json!({ "ok": true }))
            }
            CoreCommand::ResolveRemoteChangedDecision {
                id,
                restart_from_scratch,
            } => {
                if let Some(mut item) = self.db.get_download(&id)? {
                    if restart_from_scratch {
                        self.stop_and_await_worker(&id).await;
                        self.cleanup_partial_artifacts(&item);
                        let _ = self.db.delete_segments(&id);
                        item.downloaded = 0;
                        item.segments.clear();
                        let settings = self.db.load_settings().unwrap_or_default();
                        let extras = self.db.load_download_extras(&id).unwrap_or_default();
                        let eff_proxy = extras.proxy.as_ref().unwrap_or(&settings.proxy);
                        let cookies = self.db.load_decrypted_cookies(&id);
                        if let Ok(pr) = probe_url(
                            &item.url,
                            &item.headers,
                            cookies.as_deref(),
                            item.user_agent.as_deref(),
                            item.referer.as_deref(),
                            Some(eff_proxy),
                        )
                        .await
                        {
                            item.size = pr.size.or(item.size);
                            item.etag = pr.etag;
                            item.last_modified = pr.last_modified;
                            item.mode = pr.mode;
                        } else {
                            item.etag = None;
                            item.last_modified = None;
                        }
                    } else {
                        item.etag = None;
                        item.last_modified = None;
                    }
                    item.error = None;
                    item.status = DownloadStatus::Queued;
                    self.safe_upsert_download(&item, None)?;
                    self.emit_upserted(item);
                    self.resume_download(&id)?;
                }
                Ok(serde_json::json!({ "ok": true }))
            }
            CoreCommand::ResolveConflict { id, policy } => {
                if let Some(mut item) = self.db.get_download(&id)? {
                    match policy {
                        ConflictPolicy::Rename => {
                            let resolved = self.resolve_output_path_with_reserved(
                                std::path::Path::new(&item.dir),
                                &item.file_name,
                                ConflictPolicy::Rename,
                                Some(&item.id),
                            )?;
                            if let Some(new_name) =
                                resolved.file_name().and_then(|s| s.to_str())
                            {
                                item.file_name = new_name.to_string();
                            }
                            item.error = None;
                            item.status = DownloadStatus::Queued;
                            self.safe_upsert_download(&item, None)?;
                            self.emit_upserted(item);
                            self.resume_download(&id)?;
                        }
                        ConflictPolicy::Overwrite => {
                            item.error = None;
                            item.status = DownloadStatus::Queued;
                            self.safe_upsert_download(&item, None)?;
                            self.emit_upserted(item);
                            self.resume_download(&id)?;
                        }
                        ConflictPolicy::Skip => {
                            item.status = DownloadStatus::Paused;
                            item.error =
                                Some("Skipped: file already exists on disk".to_string());
                            item.speed_bps = 0;
                            item.eta_secs = None;
                            self.safe_upsert_download(&item, None)?;
                            self.emit_upserted(item);
                        }
                        ConflictPolicy::Ask => {}
                    }
                }
                Ok(serde_json::json!({ "ok": true }))
            }
            CoreCommand::SetGlobalSpeedLimit { limit_bps, enabled } => {
                let mut settings = self.db.load_settings()?;
                settings.global_speed_limit_bps = limit_bps;
                settings.speed_limiter_enabled = enabled;
                self.db.save_settings(&settings)?;
                self.refresh_effective_speed_limits();
                self.emit(CoreEvent::SettingsUpdated(Box::new(settings)));
                Ok(serde_json::json!({ "ok": true }))
            }
            CoreCommand::SetDownloadSpeedLimit { id, limit_bps } => {
                if let Some(mut item) = self.db.get_download(&id)? {
                    item.speed_limit_bps = limit_bps;
                    self.safe_upsert_download(&item, None)?;
                    if let Some(worker) = self.active_controls.lock().get(&id) {
                        if let Some(ref lim) = worker.local_limiter {
                            lim.set_limit(limit_bps);
                        }
                    }
                    self.emit_upserted(item);
                }
                Ok(serde_json::json!({ "ok": true }))
            }
            CoreCommand::SetDownloadConnections {
                id,
                max_connections,
            } => {
                if let Some(mut item) = self.db.get_download(&id)? {
                    item.max_connections = max_connections.clamp(1, 32);
                    self.safe_upsert_download(&item, None)?;
                    self.emit_upserted(item);
                }
                Ok(serde_json::json!({ "ok": true }))
            }
            CoreCommand::UpdateDownloadMeta {
                id,
                tags,
                rating,
                notes,
                post_action,
            } => {
                if let Some(mut item) = self.db.get_download(&id)? {
                    item.tags = tags;
                    item.rating = rating.min(5);
                    item.notes = notes;
                    if let Some(pa) = post_action {
                        item.post_action = pa;
                    }
                    self.safe_upsert_download(&item, None)?;
                    self.emit_upserted(item);
                }
                Ok(serde_json::json!({ "ok": true }))
            }
            CoreCommand::UpsertCategory(cat) => {
                self.db.upsert_category(&cat)?;
                Ok(serde_json::to_value(self.db.list_categories()?).unwrap())
            }
            CoreCommand::DeleteCategory { id } => {
                self.db.delete_category(&id)?;
                Ok(serde_json::to_value(self.db.list_categories()?).unwrap())
            }
            CoreCommand::UpsertQueue(q) => {
                self.db.upsert_queue(&q)?;
                self.refresh_effective_speed_limits();
                let all = self.db.list_downloads_for_queue_fifo(&q.id)?;
                let target_limit = q.max_parallel as usize;

                let (active_count, to_requeue) = {
                    let mut controls = self.active_controls.lock();
                    let mut q_active_ids = Vec::new();
                    for d in &all {
                        if let Some(worker) = controls.get_mut(&d.id) {
                            if !worker.stopping || worker.relaunch_on_exit {
                                q_active_ids.push(d.id.clone());
                            }
                        } else if d.status == DownloadStatus::Downloading {
                            q_active_ids.push(d.id.clone());
                        }
                    }
                    let count = q_active_ids.len();
                    let mut requeue = Vec::new();

                    if count > target_limit {
                        let excess = count - target_limit;
                        for id in q_active_ids.into_iter().rev().take(excess) {
                            if let Some(worker) = controls.get_mut(&id) {
                                worker.stopping = true;
                                worker.relaunch_on_exit = false;
                                worker.ctrl.pause();
                            }
                            requeue.push(id);
                        }
                    }
                    (count, requeue)
                };

                let has_active = active_count > 0;
                if has_active {
                    self.set_queue_stopped(&q.id, false);
                }

                if !to_requeue.is_empty() {
                    for id in to_requeue {
                        let _ = self.requeue_download(&id);
                    }
                } else if active_count < target_limit && (!self.is_queue_stopped(&q.id) || has_active) {
                    self.pump_queue(&q.id);
                }

                Ok(serde_json::to_value(self.db.list_queues()?).unwrap())
            }
            CoreCommand::DeleteQueue { id } => {
                if id == "main" {
                    return Err(FluxaError::Protocol("Main Queue cannot be deleted".into()));
                }
                self.set_queue_stopped(&id, false);
                self.queue_limiters.lock().remove(&id);
                self.db.delete_queue(&id)?;
                let main_items = self.db.list_downloads_for_queue_fifo("main")?;
                let mut transferred_active = false;
                for d in &main_items {
                    if d.status == DownloadStatus::Downloading {
                        transferred_active = true;
                    }
                    self.emit_upserted(d.clone());
                }
                if transferred_active {
                    self.set_queue_stopped("main", false);
                }
                if !self.is_queue_stopped("main") {
                    self.pump_queue("main");
                }
                Ok(serde_json::to_value(self.db.list_queues()?).unwrap())
            }
            CoreCommand::MoveDownloadToQueue { id, queue_id } => {
                let old_queue_id = self
                    .db
                    .get_download_queue_and_created_at(&id)?
                    .and_then(|(qid, _)| qid);

                self.db.move_download_to_queue(&id, &queue_id)?;
                if let Some(item) = self.db.get_download(&id)? {
                    if item.status == DownloadStatus::Downloading {
                        let queues = self.db.list_queues()?;
                        if let Some(target_q) = queues.into_iter().find(|q| q.id == queue_id) {
                            let active_ctrls = self.active_controls.lock();
                            let active_in_target = self
                                .db
                                .list_downloads_for_queue_fifo(&queue_id)?
                                .iter()
                                .filter(|d| {
                                    d.id != id
                                        && (active_ctrls.get(&d.id).is_some_and(|w| !w.stopping)
                                            || (d.status == DownloadStatus::Downloading
                                                && !active_ctrls.contains_key(&d.id)))
                                })
                                .count();
                            drop(active_ctrls);

                            if self.is_queue_stopped(&queue_id)
                                || active_in_target >= target_q.max_parallel as usize
                            {
                                let _ = self.requeue_download(&id);
                            } else {
                                self.emit_upserted(item);
                            }
                        } else {
                            self.emit_upserted(item);
                        }
                    } else if item.status == DownloadStatus::Queued {
                        self.emit_upserted(item);
                        self.pump_queue(&queue_id);
                    } else {
                        self.emit_upserted(item);
                    }
                }

                if let Some(ref old_qid) = old_queue_id {
                    if old_qid != &queue_id {
                        self.pump_queue(old_qid);
                    }
                }

                Ok(serde_json::json!({ "ok": true }))
            }
            CoreCommand::ReorderQueue {
                queue_id,
                ordered_download_ids,
            } => {
                self.db.reorder_queue(&queue_id, &ordered_download_ids)?;
                if let Ok(reordered) = self.db.list_downloads_for_queue_fifo(&queue_id) {
                    for d in reordered {
                        self.emit_upserted(d);
                    }
                }
                Ok(serde_json::json!({ "ok": true }))
            }
            CoreCommand::StartQueue { queue_id } => {
                self.start_queue_internal(&queue_id);
                Ok(serde_json::json!({ "ok": true }))
            }
            CoreCommand::StopQueue { queue_id } => {
                self.stop_queue_internal(&queue_id);
                Ok(serde_json::json!({ "ok": true }))
            }
            CoreCommand::UpsertSchedule(s) => {
                self.db.upsert_schedule(&s)?;
                self.refresh_effective_speed_limits();
                Ok(serde_json::to_value(self.db.list_schedules()?).unwrap())
            }
            CoreCommand::DeleteSchedule { id } => {
                self.db.delete_schedule(&id)?;
                self.refresh_effective_speed_limits();
                Ok(serde_json::to_value(self.db.list_schedules()?).unwrap())
            }
            CoreCommand::CancelFinishActionCountdown => {
                if let Some(h) = self.countdown_handle.lock().take() {
                    h.cancel();
                }
                self.emit(CoreEvent::ScheduleCountdownCancelled);
                Ok(serde_json::json!({ "ok": true }))
            }
            CoreCommand::TriggerFinishAction {
                action,
                countdown_seconds,
            } => {
                let secs = countdown_seconds.unwrap_or(60);
                self.start_finish_action_countdown(action, secs);
                Ok(serde_json::json!({ "ok": true }))
            }
            CoreCommand::UpsertSiteRule(rule) => {
                self.db.upsert_site_rule(&rule)?;
                Ok(serde_json::to_value(self.db.list_site_rules()?).unwrap())
            }
            CoreCommand::DeleteSiteRule { id } => {
                self.db.delete_site_rule(&id)?;
                Ok(serde_json::to_value(self.db.list_site_rules()?).unwrap())
            }
            CoreCommand::UpdateSettings(mut settings) => {
                settings.max_network_retries = settings.max_network_retries.min(20);
                *self.max_network_retries_override.write() = Some(settings.max_network_retries);
                self.db.save_settings(&settings)?;
                if !settings.prevent_sleep_while_downloading {
                    self.get_power_controller().set_prevent_sleep(false);
                }
                self.refresh_effective_speed_limits();
                self.emit(CoreEvent::SettingsUpdated(settings.clone()));
                Ok(serde_json::to_value(*settings).unwrap())
            }
            CoreCommand::ExpandBatchPattern { pattern } => {
                let urls = expand_batch_pattern(&pattern)?;
                Ok(serde_json::to_value(urls).unwrap())
            }
            CoreCommand::CheckLinks { urls } => {
                let settings = self.db.load_settings()?;
                let checked = check_links_batch(&urls, Some(&settings.proxy)).await;
                Ok(serde_json::to_value(checked).unwrap())
            }
            CoreCommand::PreviewSiteGrabber(mut req) => {
                req.max_depth = req.max_depth.clamp(1, 3);
                req.max_files = req.max_files.clamp(1, 500);
                let settings = self.db.load_settings()?;
                let cats = self.db.list_categories()?;
                let preview = crawl_site_grabber(&req, &cats, Some(&settings.proxy)).await?;
                Ok(serde_json::to_value(preview).unwrap())
            }
            CoreCommand::ComputeFileChecksum { id, algo } => {
                let d = self
                    .db
                    .get_download(&id)?
                    .or_else(|| self.downloads.read().get(&id).cloned())
                    .ok_or(FluxaError::NotFound(id))?;
                if d.status != DownloadStatus::Completed {
                    return Err(FluxaError::Io(
                        "Checksum computation requires a completed download".to_string(),
                    ));
                }
                let path = PathBuf::from(&d.dir).join(&d.file_name);
                if !path.exists() {
                    return Err(FluxaError::Io(format!(
                        "File not found on disk: {}",
                        path.display()
                    )));
                }
                if path.is_dir() {
                    return Err(FluxaError::Io(
                        "Cannot compute single-file checksum on a directory download".to_string(),
                    ));
                }
                let hex_digest =
                    tokio::task::spawn_blocking(move || compute_file_checksum(&path, algo))
                        .await
                        .map_err(|e| FluxaError::Io(format!("checksum task failed: {e}")))??;
                Ok(serde_json::json!({ "algo": algo, "checksum": hex_digest }))
            }
            CoreCommand::VerifyChecksum { id, algo, expected } => {
                let initial = self
                    .db
                    .get_download(&id)?
                    .or_else(|| self.downloads.read().get(&id).cloned())
                    .ok_or_else(|| FluxaError::NotFound(id.clone()))?;
                if initial.status != DownloadStatus::Completed {
                    return Err(FluxaError::Io(
                        "Checksum verification requires a completed download".to_string(),
                    ));
                }
                let path = PathBuf::from(&initial.dir).join(&initial.file_name);
                if !path.exists() {
                    return Err(FluxaError::Io(format!(
                        "File not found on disk: {}",
                        path.display()
                    )));
                }
                if path.is_dir() {
                    return Err(FluxaError::Io(
                        "Cannot compute single-file checksum on a directory download".to_string(),
                    ));
                }

                let actual =
                    tokio::task::spawn_blocking(move || compute_file_checksum(&path, algo))
                        .await
                        .map_err(|e| FluxaError::Io(format!("checksum task failed: {e}")))??;

                if self.is_cancelled_or_deleted(&id) {
                    return Err(FluxaError::Cancelled);
                }

                let mut d = self
                    .db
                    .get_download(&id)?
                    .or_else(|| self.downloads.read().get(&id).cloned())
                    .ok_or_else(|| FluxaError::NotFound(id.clone()))?;

                let normalized_expected = expected
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .or_else(|| {
                        d.expected_checksum
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                    });

                let matched = normalized_expected
                    .as_deref()
                    .map(|exp| exp.eq_ignore_ascii_case(&actual));

                d.checksum_algo = Some(algo);
                d.expected_checksum = normalized_expected.clone();
                d.computed_checksum = Some(actual.clone());
                self.safe_upsert_download(&d, None)?;
                self.emit_upserted(d);

                let result = fluxa_common::ChecksumVerifyResult {
                    algo,
                    actual,
                    expected: normalized_expected,
                    matched,
                };
                Ok(serde_json::to_value(result).unwrap())
            }
            CoreCommand::ExportBackup { destination_path } => {
                let mut settings = self.db.load_settings()?;
                settings.proxy.password = None;

                let mut site_rules = self.db.list_site_rules()?;
                for rule in &mut site_rules {
                    if let Some(ref mut p) = rule.proxy {
                        p.password = None;
                    }
                    rule.headers.retain(|k, _| {
                        !matches!(
                            k.trim().to_ascii_lowercase().as_str(),
                            "authorization" | "cookie" | "proxy-authorization"
                        )
                    });
                }

                let mut downloads = self.db.list_downloads()?;
                for d in &mut downloads {
                    d.url = fluxa_engine::redact_ftp_credentials(&d.url);
                    if let Some(ref fu) = d.final_url {
                        d.final_url = Some(fluxa_engine::redact_ftp_credentials(fu));
                    }
                    for m in &mut d.mirrors {
                        *m = fluxa_engine::redact_ftp_credentials(m);
                    }
                    d.headers.retain(|k, _| {
                        !matches!(
                            k.trim().to_ascii_lowercase().as_str(),
                            "authorization" | "cookie" | "proxy-authorization"
                        )
                    });
                }

                let archive = FluxaBackupArchive {
                    version: 1,
                    settings,
                    categories: self.db.list_categories()?,
                    queues: self.db.list_queues()?,
                    schedules: self.db.list_schedules()?,
                    site_rules,
                    stats_daily: self.db.list_daily_stats()?,
                    downloads,
                };
                write_backup_file(std::path::Path::new(&destination_path), &archive)?;
                Ok(serde_json::json!({ "ok": true }))
            }
            CoreCommand::ImportBackup { source_path } => {
                let mut archive = read_backup_file(std::path::Path::new(&source_path))?;
                // Sanitize imported command/executable settings & actions to prevent untrusted
                // backup archives from persisting arbitrary executables or shell commands.
                if !archive.settings.antivirus_command.trim().is_empty() {
                    archive.settings.antivirus_command.clear();
                    archive.settings.antivirus_enabled = false;
                }
                archive.settings.yt_dlp_path = None;
                archive.settings.ffmpeg_path = None;
                if matches!(
                    archive.settings.default_post_queue_action,
                    FinishScheduleAction::RunCommand(_)
                ) {
                    archive.settings.default_post_queue_action = FinishScheduleAction::None;
                }
                archive.settings.max_network_retries = archive.settings.max_network_retries.min(20);
                *self.max_network_retries_override.write() =
                    Some(archive.settings.max_network_retries);
                self.db.save_settings(&archive.settings)?;
                for cat in archive.categories {
                    self.db.upsert_category(&cat)?;
                }
                for q in archive.queues {
                    self.db.upsert_queue(&q)?;
                }
                for mut s in archive.schedules {
                    if matches!(s.action_on_finish, FinishScheduleAction::RunCommand(_)) {
                        s.action_on_finish = FinishScheduleAction::None;
                    }
                    self.db.upsert_schedule(&s)?;
                }
                for r in archive.site_rules {
                    self.db.upsert_site_rule(&r)?;
                }
                for stat in archive.stats_daily {
                    let _ = self.db.upsert_daily_stats(&stat);
                }
                for mut d in archive.downloads {
                    d.file_name = fluxa_engine::sanitize_windows_filename(&d.file_name);
                    if matches!(d.post_action, fluxa_common::PostDownloadAction::RunCommand(_)) {
                        d.post_action = fluxa_common::PostDownloadAction::None;
                    }
                    if matches!(
                        d.status,
                        DownloadStatus::Downloading
                            | DownloadStatus::Retrying
                            | DownloadStatus::Probing
                            | DownloadStatus::Merging
                            | DownloadStatus::Verifying
                    ) {
                        d.status = DownloadStatus::Paused;
                        d.speed_bps = 0;
                        d.eta_secs = None;
                    }
                    self.cancelled_ids.lock().remove(&d.id);
                    self.batcher.unremove_download(&d.id);
                    self.db.upsert_download(&d, None)?;
                }
                if let Ok(reloaded) = self.db.list_downloads() {
                    let mut map = self.downloads.write();
                    map.clear();
                    for item in reloaded {
                        map.insert(item.id.clone(), item);
                    }
                }
                if !archive.settings.prevent_sleep_while_downloading {
                    self.get_power_controller().set_prevent_sleep(false);
                }
                self.refresh_effective_speed_limits();
                self.emit(CoreEvent::SettingsUpdated(Box::new(archive.settings)));
                Ok(serde_json::to_value(self.get_initial_state()?).unwrap())
            }
            CoreCommand::ImportExternalUrls { format, content } => {
                let urls = parse_external_import_urls(&format, &content)?;
                Ok(serde_json::to_value(urls).unwrap())
            }
            CoreCommand::SearchDownloads { query } => {
                let matches = self.db.search_downloads(&query)?;
                Ok(serde_json::to_value(matches).unwrap())
            }
            CoreCommand::CheckWeeklyRelease => {
                let settings = self.db.load_settings()?;
                if let Some((latest_version, release_url)) =
                    check_github_release_if_newer(None, Some(&settings.proxy)).await?
                {
                    self.emit(CoreEvent::UpdateNotice {
                        latest_version: latest_version.clone(),
                        release_url: release_url.clone(),
                    });
                    return Ok(serde_json::json!({
                        "update_available": true,
                        "latest_version": latest_version,
                        "release_url": release_url
                    }));
                }
                Ok(serde_json::json!({ "update_available": false }))
            }
            CoreCommand::UpdateYtDlpBinary => Err(FluxaError::Protocol(
                "Automatic yt-dlp self-update is not built into Fluxa yet. Please update yt-dlp via winget/scoop or select a custom executable path in Settings -> Media Tools."
                    .into(),
            )),
            CoreCommand::OpenFolder { path, download_id } => {
                let p = std::path::PathBuf::from(&path);
                let matching_item = if let Some(ref did) = download_id {
                    self.db.get_download(did).ok().flatten()
                } else if let Ok(downloads) = self.db.list_downloads() {
                    let mut fallback = None;
                    let mut completed_match = None;
                    for d in downloads {
                        if matches_download_target_path(&d, &p) {
                            if d.status == DownloadStatus::Completed {
                                completed_match = Some(d);
                                break;
                            } else if fallback.is_none() {
                                fallback = Some(d);
                            }
                        }
                    }
                    completed_match.or(fallback)
                } else {
                    None
                };

                let target_to_open = if let Some(mut item) = matching_item {
                    if item.status == DownloadStatus::Completed {
                        let check_path = if download_id.is_some()
                            && !item.dir.trim().is_empty()
                            && !item.file_name.trim().is_empty()
                        {
                            std::path::PathBuf::from(&item.dir).join(&item.file_name)
                        } else {
                            p.clone()
                        };
                        if !check_path.exists() {
                            let err_msg =
                                "File not found on disk — it may have been moved or deleted"
                                    .to_string();
                            crate::log_error!(
                                "OpenFolder: Completed download file missing on disk: {}",
                                check_path.display()
                            );
                            item.error = Some(err_msg.clone());
                            let _ = self.safe_upsert_download(&item, None);
                            self.emit_upserted(item);
                            return Err(FluxaError::Io(err_msg));
                        }
                        check_path
                    } else {
                        let mem_downloaded = self
                            .downloads
                            .read()
                            .get(&item.id)
                            .map(|d| d.downloaded)
                            .unwrap_or(0);
                        let seg_downloaded: u64 = self
                            .db
                            .load_segments(&item.id)
                            .unwrap_or_default()
                            .iter()
                            .map(|s| s.downloaded)
                            .sum();
                        let effective_downloaded =
                            item.downloaded.max(mem_downloaded).max(seg_downloaded);
                        let mut check_item = item.clone();
                        check_item.downloaded = effective_downloaded;

                        if effective_downloaded > 0 && !self.check_partial_file_exists(&check_item)
                        {
                            let err_msg =
                                "Partial file not found on disk — it may have been deleted"
                                    .to_string();
                            crate::log_error!(
                                "OpenFolder: In-progress download partial file missing on disk: id={}, path={}",
                                item.id,
                                path
                            );
                            return Err(FluxaError::Io(err_msg));
                        }

                        let dest_dir = if !item.dir.trim().is_empty() {
                            std::path::PathBuf::from(item.dir.trim())
                        } else {
                            p.parent()
                                .map(|pp| pp.to_path_buf())
                                .unwrap_or_else(|| p.clone())
                        };

                        if !dest_dir.exists() || !dest_dir.is_dir() {
                            let err_msg = "Destination folder not found on disk".to_string();
                            crate::log_error!(
                                "OpenFolder: Destination folder missing on disk: id={}, dir={}",
                                item.id,
                                dest_dir.display()
                            );
                            return Err(FluxaError::Io(err_msg));
                        }
                        dest_dir
                    }
                } else {
                    p.clone()
                };

                match crate::post_actions::open_folder(&target_to_open).await {
                    Ok(()) => {
                        crate::log_info!(
                            "OpenFolder succeeded for path: {}",
                            target_to_open.display()
                        );
                        Ok(serde_json::json!({ "ok": true }))
                    }
                    Err(e) => {
                        crate::log_error!(
                            "OpenFolder failed for path '{}': {e}",
                            target_to_open.display()
                        );
                        Err(e)
                    }
                }
            }
            CoreCommand::OpenFile {
                path: _ignored_caller_path,
                download_id,
            } => {
                let Some(did) = download_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    return Err(FluxaError::SecurityViolation(
                        "OpenFile requires a valid completed download_id".to_string(),
                    ));
                };

                let matching_item = self
                    .db
                    .get_download(&did.to_string())?
                    .or_else(|| self.downloads.read().get(did).cloned());

                let Some(mut item) = matching_item else {
                    return Err(FluxaError::NotFound(format!(
                        "Download not found for OpenFile: {did}"
                    )));
                };

                if item.status != DownloadStatus::Completed {
                    return Err(FluxaError::Io(
                        "Download is not yet completed".to_string(),
                    ));
                }

                let derived_path = std::path::PathBuf::from(&item.dir).join(&item.file_name);
                if !derived_path.exists() {
                    let err_msg =
                        "File not found on disk — it may have been moved or deleted".to_string();
                    crate::log_error!(
                        "OpenFile: Completed download file missing on disk: {}",
                        derived_path.display()
                    );
                    item.error = Some(err_msg.clone());
                    let _ = self.safe_upsert_download(&item, None);
                    self.emit_upserted(item);
                    return Err(FluxaError::Io(err_msg));
                }
                if !derived_path.is_file() {
                    return Err(FluxaError::Io(
                        "Target is a directory; use Open Folder instead".to_string(),
                    ));
                }

                match crate::post_actions::open_file(&derived_path).await {
                    Ok(()) => {
                        crate::log_info!(
                            "OpenFile succeeded for id={}, path={}",
                            did,
                            derived_path.display()
                        );
                        Ok(serde_json::json!({ "ok": true }))
                    }
                    Err(e) => {
                        crate::log_error!(
                            "OpenFile failed for id={}, path='{}': {e}",
                            did,
                            derived_path.display()
                        );
                        Err(e)
                    }
                }
            }
            CoreCommand::LogClientError { message, stack } => {
                if let Some(ref st) = stack {
                    crate::log_error!("[UI Client Error] {message}\nStack: {st}");
                } else {
                    crate::log_error!("[UI Client Error] {message}");
                }
                Ok(serde_json::json!({ "ok": true }))
            }
            CoreCommand::GetNativeHostStatus => {
                let (host_exe, manifest_path) = self.resolve_native_host_paths();
                let status = crate::ipc::get_firefox_native_host_status(&host_exe, &manifest_path);
                Ok(serde_json::to_value(status).unwrap())
            }
            CoreCommand::InstallFirefoxNativeHost => {
                let (host_exe, manifest_path) = self.resolve_native_host_paths();
                crate::ipc::register_firefox_native_host(&host_exe, &manifest_path)?;
                let status = crate::ipc::get_firefox_native_host_status(&host_exe, &manifest_path);
                Ok(serde_json::to_value(status).unwrap())
            }
            CoreCommand::SetExtraChromiumExtensionIds { ids } => {
                let (host_exe, manifest_path) = self.resolve_native_host_paths();
                crate::ipc::save_extra_chromium_extension_ids(&manifest_path, &ids)?;
                crate::ipc::register_firefox_native_host(&host_exe, &manifest_path)?;
                let status = crate::ipc::get_firefox_native_host_status(&host_exe, &manifest_path);
                Ok(serde_json::to_value(status).unwrap())
            }
            CoreCommand::GetSidecarStatus => {
                let settings = self.db.load_settings().unwrap_or_default();
                let status = fluxa_media::get_sidecars_status(&settings, &self.data_dir).await;
                Ok(serde_json::to_value(status).unwrap())
            }
            CoreCommand::ProbeMediaUrl {
                url,
                cookies,
                referrer,
                user_agent,
            } => {
                fluxa_media::validate_http_media_url(&url)?;
                let settings = self.db.load_settings().unwrap_or_default();
                let result = fluxa_media::probe_media_url(
                    &url,
                    cookies.as_deref(),
                    referrer.as_deref(),
                    user_agent.as_deref(),
                    &settings,
                    &self.data_dir,
                )
                .await?;
                Ok(serde_json::to_value(result).unwrap())
            }
            CoreCommand::GetStats => {
                let downloads = self.db.list_downloads()?;
                let categories = self.db.list_categories()?;
                let daily_rows = self.db.list_daily_stats()?;

                let daily_map: HashMap<String, fluxa_common::DailyStats> = daily_rows
                    .iter()
                    .cloned()
                    .map(|d| (d.date.clone(), d))
                    .collect();

                let today = chrono::Local::now().date_naive();
                let today_str = today.format("%Y-%m-%d").to_string();
                let (today_bytes, today_count) = daily_map
                    .get(&today_str)
                    .map(|d| (d.bytes_down, d.downloads_count))
                    .unwrap_or((0, 0));

                let mut daily_history = Vec::with_capacity(7);
                for days_ago in (0..7).rev() {
                    let day = today - chrono::Duration::days(days_ago);
                    let key = day.format("%Y-%m-%d").to_string();
                    if let Some(entry) = daily_map.get(&key) {
                        daily_history.push(entry.clone());
                    } else {
                        daily_history.push(fluxa_common::DailyStats {
                            date: key,
                            bytes_down: 0,
                            bytes_up: 0,
                            downloads_count: 0,
                        });
                    }
                }

                let daily_total_bytes: u64 = daily_rows.iter().map(|d| d.bytes_down).sum();
                let daily_total_count: u32 = daily_rows.iter().map(|d| d.downloads_count).sum();

                let mut completed_bytes: u64 = 0;
                let mut completed_count: u32 = 0;
                let mut cat_agg: HashMap<String, (u32, u64)> = HashMap::new();

                for dl in &downloads {
                    if dl.status == DownloadStatus::Completed {
                        let bytes = dl.downloaded.max(dl.size.unwrap_or(0));
                        completed_bytes = completed_bytes.saturating_add(bytes);
                        completed_count = completed_count.saturating_add(1);
                        let entry = cat_agg.entry(dl.category_id.clone()).or_insert((0, 0));
                        entry.0 = entry.0.saturating_add(1);
                        entry.1 = entry.1.saturating_add(bytes);
                    }
                }

                let cat_meta: HashMap<&str, (&str, &str)> = categories
                    .iter()
                    .map(|c| (c.id.as_str(), (c.name.as_str(), c.color.as_str())))
                    .collect();

                let mut category_breakdown: Vec<fluxa_common::CategoryStat> = cat_agg
                    .into_iter()
                    .map(|(cat_id, (count, total_bytes))| {
                        let (name, color) = cat_meta
                            .get(cat_id.as_str())
                            .copied()
                            .unwrap_or((cat_id.as_str(), "#64748B"));
                        fluxa_common::CategoryStat {
                            category_id: cat_id.clone(),
                            category_name: name.to_string(),
                            color: color.to_string(),
                            count,
                            total_bytes,
                        }
                    })
                    .collect();
                category_breakdown.sort_by(|a, b| {
                    b.total_bytes
                        .cmp(&a.total_bytes)
                        .then_with(|| b.count.cmp(&a.count))
                });

                let summary = fluxa_common::DownloadStatsSummary {
                    total_downloaded_bytes: daily_total_bytes.max(completed_bytes),
                    total_completed_count: daily_total_count.max(completed_count),
                    today_bytes,
                    today_count,
                    peak_speed_bps: self.peak_speed_bps.load(Ordering::Relaxed),
                    category_breakdown,
                    daily_history,
                };
                Ok(serde_json::to_value(summary).unwrap())
            }
        }
    }

    pub async fn handle_extension_message(
        self: &Arc<Self>,
        line: &str,
    ) -> HostToExtensionMessage {
        let parsed: Result<ExtensionToHostMessage, _> = serde_json::from_str(line.trim());
        if let Ok(ref msg) = parsed {
            if let Err(err) = fluxa_common::validate_extension_message(msg) {
                return HostToExtensionMessage::Error {
                    ok: false,
                    error: "security_violation".into(),
                    message: err.to_string(),
                };
            }
        }
        match parsed {
            Ok(ExtensionToHostMessage::Ping) => HostToExtensionMessage::StatusAck {
                ok: true,
                app_name: fluxa_common::brand::APP_NAME.to_string(),
                version: fluxa_common::brand::APP_VERSION.to_string(),
                connected: true,
                active_downloads: self.active_download_count(),
            },
            Ok(ExtensionToHostMessage::OpenApp) => {
                self.request_window_focus();
                HostToExtensionMessage::StatusAck {
                    ok: true,
                    app_name: fluxa_common::brand::APP_NAME.to_string(),
                    version: fluxa_common::brand::APP_VERSION.to_string(),
                    connected: true,
                    active_downloads: self.active_download_count(),
                }
            }
            Ok(ExtensionToHostMessage::Handshake { .. }) => HostToExtensionMessage::HandshakeAck {
                ok: true,
                app_name: fluxa_common::brand::APP_NAME.to_string(),
                host_version: fluxa_common::brand::APP_VERSION.to_string(),
                core_running: true,
            },
            Ok(ExtensionToHostMessage::CaptureDownload {
                url,
                file_name,
                referer,
                user_agent,
                cookies,
                headers,
                size,
                content_type: _,
                page_url,
                open_dialog,
                queue_id,
                media_type,
                auto_start,
            }) => {
                let start_mode = if auto_start.unwrap_or(true) {
                    StartMode::StartNow
                } else {
                    StartMode::AddToQueue
                };
                let req = AddDownloadRequest {
                    url,
                    mirrors: Vec::new(),
                    file_name,
                    dir: None,
                    category_id: None,
                    queue_id,
                    max_connections: None,
                    speed_limit_bps: None,
                    referer,
                    user_agent,
                    headers,
                    cookies,
                    auth: None,
                    proxy: None,
                    ignore_tls_errors: None,
                    checksum_algo: None,
                    expected_checksum: None,
                    conflict_policy: Default::default(),
                    start_mode,
                    post_action: Default::default(),
                    media_type,
                    media_format_id: None,
                    torrent_bytes_b64: None,
                    subtitle_langs: None,
                    audio_only_format: None,
                    selected_file_indices: None,
                    sequential_torrent: None,
                    tags: Vec::new(),
                    notes: None,
                    page_url,
                    known_size: size,
                };

                if open_dialog {
                    self.request_window_focus();
                    self.enqueue_or_emit_capture(req);
                    HostToExtensionMessage::DownloadAccepted {
                        ok: true,
                        download_id: "dialog".into(),
                    }
                } else {
                    match self.add_download(req).await {
                        Ok(item) => HostToExtensionMessage::DownloadAccepted {
                            ok: true,
                            download_id: item.id,
                        },
                        Err(err) => HostToExtensionMessage::Error {
                            ok: false,
                            error: "add_download_failed".into(),
                            message: err.to_string(),
                        },
                    }
                }
            }
            Ok(ExtensionToHostMessage::SniffedMedia(media)) => {
                self.record_sniffed_media(media);
                HostToExtensionMessage::DownloadAccepted {
                    ok: true,
                    download_id: "sniffed".into(),
                }
            }
            Ok(ExtensionToHostMessage::GetTabMedia { tab_id }) => {
                let items = self.list_tab_media(tab_id);
                HostToExtensionMessage::TabMediaList {
                    ok: true,
                    tab_id,
                    items,
                }
            }
            Ok(ExtensionToHostMessage::BatchLinks {
                urls,
                referer,
                cookies,
                page_url,
                queue_id,
                auto_start,
            }) => {
                self.request_window_focus();
                let start_mode = if auto_start.unwrap_or(false) {
                    StartMode::StartNow
                } else {
                    StartMode::AddToQueue
                };
                let cookie_source_url = page_url.as_deref().or(referer.as_deref());
                for u in urls {
                    // Never leak first-party page cookies onto cross-site / third-party URLs
                    let safe_cookies = match (cookie_source_url, cookies.as_ref()) {
                        (Some(src), Some(c)) if is_same_site_domain(src, &u) => Some(c.clone()),
                        _ => None,
                    };
                    let req = AddDownloadRequest {
                        url: u,
                        mirrors: Vec::new(),
                        file_name: None,
                        dir: None,
                        category_id: None,
                        queue_id: queue_id.clone().or_else(|| Some("main".into())),
                        max_connections: None,
                        speed_limit_bps: None,
                        referer: referer.clone(),
                        user_agent: None,
                        headers: Default::default(),
                        cookies: safe_cookies,
                        auth: None,
                        proxy: None,
                        ignore_tls_errors: None,
                        checksum_algo: None,
                        expected_checksum: None,
                        conflict_policy: Default::default(),
                        start_mode,
                        post_action: Default::default(),
                        media_type: None,
                        media_format_id: None,
                        torrent_bytes_b64: None,
                        subtitle_langs: None,
                        audio_only_format: None,
                        selected_file_indices: None,
                        sequential_torrent: None,
                        tags: Vec::new(),
                        notes: None,
                        page_url: page_url.clone(),
                        known_size: None,
                    };
                    let _ = self.add_download(req).await;
                }
                HostToExtensionMessage::DownloadAccepted {
                    ok: true,
                    download_id: "batch".into(),
                }
            }
            Ok(ExtensionToHostMessage::SupplyRefreshedLink {
                download_id,
                new_url,
                cookies,
                headers,
            }) => {
                let _ = self
                    .handle_command(CoreCommand::RefreshExpiredLink {
                        id: download_id.clone(),
                        new_url,
                        cookies,
                        headers,
                    })
                    .await;
                HostToExtensionMessage::DownloadAccepted {
                    ok: true,
                    download_id,
                }
            }
            Err(err) => HostToExtensionMessage::Error {
                ok: false,
                error: "malformed_request".into(),
                message: format!("Malformed message: {err}"),
            },
        }
    }

    pub fn record_sniffed_media(&self, item: SniffedMediaItem) {
        const MAX_SNIFFED_MEDIA_ITEMS: usize = 200;
        let mut guard = self.sniffed_media.lock();
        if !guard.iter().any(|x| x.media_url == item.media_url) {
            while guard.len() >= MAX_SNIFFED_MEDIA_ITEMS {
                guard.pop_front();
            }
            guard.push_back(item.clone());
            drop(guard);
            self.emit(CoreEvent::MediaSniffed(item));
        }
    }

    pub fn list_tab_media(&self, tab_id: i64) -> Vec<SniffedMediaItem> {
        self.sniffed_media
            .lock()
            .iter()
            .filter(|m| m.tab_id == tab_id)
            .cloned()
            .collect()
    }
}

fn domain_matches_pattern(host: &str, raw_pattern: &str) -> bool {
    let host_norm = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if host_norm.is_empty() {
        return false;
    }
    let trimmed = raw_pattern.trim();
    let extracted = url::Url::parse(trimmed)
        .ok()
        .and_then(|parsed| parsed.host_str().map(str::to_string));
    let pat_src = extracted.as_deref().unwrap_or(trimmed);
    let pat = pat_src
        .split('/')
        .next()
        .unwrap_or(pat_src)
        .trim_start_matches("*.")
        .trim_start_matches('.')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if pat.is_empty() {
        return false;
    }
    host_norm == pat || host_norm.ends_with(&format!(".{pat}"))
}

fn match_category_for_url_and_ext(
    url_str: &str,
    ext: &str,
    categories: &[fluxa_common::Category],
) -> String {
    if let Ok(parsed) = url::Url::parse(url_str) {
        if let Some(host) = parsed.host_str() {
            for cat in categories {
                if cat
                    .domain_rules
                    .iter()
                    .any(|rule| domain_matches_pattern(host, rule))
                {
                    return cat.id.clone();
                }
            }
        }
    }
    match_category_for_extension(ext, categories)
}

fn registrable_site(host: &str) -> String {
    let h = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if h.is_empty()
        || h == "localhost"
        || h.parse::<std::net::IpAddr>().is_ok()
        || !h.contains('.')
    {
        return h;
    }
    const MULTI_PART_SUFFIXES: &[&str] = &[
        "co.uk", "org.uk", "gov.uk", "ac.uk", "com.au", "net.au", "org.au", "co.nz", "co.jp",
        "ne.jp", "or.jp", "com.br", "com.mx", "com.cn", "com.tw", "com.hk", "com.sg", "co.in",
        "co.kr", "co.za", "com.tr", "com.ua", "com.ar", "com.pl", "com.es", "co.id",
    ];
    let parts: Vec<&str> = h.split('.').collect();
    if parts.len() >= 3 {
        let last2 = format!("{}.{}", parts[parts.len() - 2], parts[parts.len() - 1]);
        if MULTI_PART_SUFFIXES.contains(&last2.as_str()) {
            return format!("{}.{}", parts[parts.len() - 3], last2);
        }
    }
    if parts.len() >= 2 {
        format!("{}.{}", parts[parts.len() - 2], parts[parts.len() - 1])
    } else {
        h
    }
}

fn is_same_site_domain(source_url: &str, target_url: &str) -> bool {
    let (Ok(src), Ok(dst)) = (url::Url::parse(source_url), url::Url::parse(target_url)) else {
        return false;
    };
    let (Some(sh), Some(dh)) = (src.host_str(), dst.host_str()) else {
        return false;
    };
    let s1 = registrable_site(sh);
    let s2 = registrable_site(dh);
    !s1.is_empty() && s1 == s2
}

fn extract_ytdlp_url_id(raw_url: &str) -> Option<String> {
    let parsed = url::Url::parse(raw_url).ok()?;
    for (k, v) in parsed.query_pairs() {
        if k == "v" && v.len() >= 6 && v.len() <= 32 {
            return Some(v.into_owned());
        }
    }
    parsed
        .path_segments()
        .and_then(|mut segs| segs.rfind(|s| !s.is_empty()))
        .filter(|s| s.len() >= 6 && s.len() <= 64 && !matches!(*s, "watch" | "video" | "videos"))
        .map(str::to_string)
}

pub fn matches_download_target_path(item: &DownloadItem, target: &std::path::Path) -> bool {
    let item_path = if item.dir.is_empty() {
        std::path::PathBuf::from(&item.file_name)
    } else {
        std::path::Path::new(&item.dir).join(&item.file_name)
    };
    normalize_path_for_compare(&item_path) == normalize_path_for_compare(target)
}

fn normalize_path_for_compare(p: &std::path::Path) -> String {
    let raw = p.to_string_lossy();
    let mut s = if let Some(unc) = raw
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| raw.strip_prefix(r"\\?\unc\"))
    {
        format!(r"\\{unc}")
    } else {
        raw.strip_prefix(r"\\?\").unwrap_or(&raw).to_string()
    };
    s = s.replace('/', "\\");
    while s.ends_with('\\') && s.len() > 3 {
        s.pop();
    }
    #[cfg(windows)]
    {
        s.to_lowercase()
    }
    #[cfg(not(windows))]
    {
        s
    }
}

#[cfg(windows)]
fn resolve_current_user_pipe_sddl() -> Option<&'static str> {
    use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, HANDLE};
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows_sys::Win32::Security::{
        GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    const _: () = assert!(std::mem::align_of::<u64>() >= std::mem::align_of::<TOKEN_USER>());
    static OWNER_SDDL: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();

    OWNER_SDDL
        .get_or_init(|| unsafe {
            let mut token: HANDLE = std::ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return None;
            }
            let mut needed: u32 = 0;
            let _ = GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut needed);
            let mut aligned_buf = vec![0u64; (needed as usize).div_ceil(8)];
            let cap_bytes = (aligned_buf.len() * std::mem::size_of::<u64>()) as u32;
            let sid_opt = if needed > 0
                && GetTokenInformation(
                    token,
                    TokenUser,
                    aligned_buf.as_mut_ptr() as *mut core::ffi::c_void,
                    cap_bytes,
                    &mut needed,
                ) != 0
            {
                let token_user = &*(aligned_buf.as_ptr() as *const TOKEN_USER);
                let mut sid_ptr: *mut u16 = std::ptr::null_mut();
                if ConvertSidToStringSidW(token_user.User.Sid, &mut sid_ptr) != 0
                    && !sid_ptr.is_null()
                {
                    let mut len = 0usize;
                    while *sid_ptr.add(len) != 0 {
                        len += 1;
                    }
                    let sid_str =
                        String::from_utf16_lossy(std::slice::from_raw_parts(sid_ptr, len));
                    LocalFree(sid_ptr as *mut core::ffi::c_void);
                    Some(format!("D:P(A;;GA;;;{sid_str})"))
                } else {
                    None
                }
            } else {
                None
            };
            CloseHandle(token);
            sid_opt
        })
        .as_deref()
}

#[cfg(windows)]
fn create_owner_only_named_pipe(
    pipe_name: &str,
    first_instance: bool,
    mut opts: tokio::net::windows::named_pipe::ServerOptions,
) -> std::io::Result<tokio::net::windows::named_pipe::NamedPipeServer> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;

    opts.first_pipe_instance(first_instance);

    let Some(sddl) = resolve_current_user_pipe_sddl() else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "Failed to resolve current user SID for owner-only named pipe DACL",
        ));
    };

    let sddl_wide: Vec<u16> = sddl.encode_utf16().chain(std::iter::once(0)).collect();
    let mut sd: *mut core::ffi::c_void = std::ptr::null_mut();
    let ok = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl_wide.as_ptr(),
            SDDL_REVISION_1,
            &mut sd,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 || sd.is_null() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "Failed to build owner-only security descriptor for named pipe",
        ));
    }

    let mut sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd,
        bInheritHandle: 0,
    };
    let res = unsafe {
        opts.create_with_security_attributes_raw(
            pipe_name,
            &mut sa as *mut SECURITY_ATTRIBUTES as *mut core::ffi::c_void,
        )
    };
    unsafe {
        LocalFree(sd);
    }
    res
}
