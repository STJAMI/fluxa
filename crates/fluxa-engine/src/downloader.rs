//! Multi-connection HTTP/HTTPS downloader with IDM-style dynamic segmentation,
//! work stealing, slow-connection restart, exponential backoff + jitter,
//! `If-Range` ETag/Last-Modified validation, mirror rotation, and crash-safe segment callbacks.
//! Blueprint §4.1–§4.4.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use fluxa_common::{
    brand::DEFAULT_USER_AGENT, AuthCredentials, ChecksumAlgo, DownloadId, FluxaError, FluxaResult,
    ProxyConfig, ProxyKind, SegmentRecord, SegmentView, StreamMode,
};
use futures_util::StreamExt;
use parking_lot::Mutex;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use tokio::sync::Notify;

use crate::checksum::verify_file_checksum;
use crate::limiter::HierarchicalLimiter;
use crate::planner::{plan_initial_segments, try_split_largest_segment, MIN_SPLIT_SIZE};
use crate::storage_io::{
    part_file_path, write_mark_of_the_web, PositionalFileWriter, SegmentWriteBuffer,
};

/// Flush threshold per segment so crash/kill recovery never loses more than a small in-flight slice
/// and persisted `SegmentRecord.downloaded` always reflects bytes physically written to `.fluxa-part`.
const CRASH_SAFE_FLUSH_BYTES: usize = 128 * 1024;

#[derive(Debug, Clone)]
pub struct EngineJobConfig {
    pub id: DownloadId,
    pub url: String,
    pub mirrors: Vec<String>,
    pub output_dir: PathBuf,
    pub file_name: String,
    pub total_size: Option<u64>,
    pub mode: StreamMode,
    pub max_connections: u8,
    pub headers: BTreeMap<String, String>,
    pub cookies: Option<String>,
    pub referer: Option<String>,
    pub user_agent: Option<String>,
    pub auth: Option<AuthCredentials>,
    pub proxy: Option<ProxyConfig>,
    pub ignore_tls_errors: bool,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub checksum_algo: Option<ChecksumAlgo>,
    pub expected_checksum: Option<String>,
    pub write_motw: bool,
    pub max_segment_retries: u8,
    pub chunk_stall_timeout: Option<Duration>,
    pub temp_dir: Option<PathBuf>,
}

impl EngineJobConfig {
    pub fn final_path(&self) -> PathBuf {
        self.output_dir.join(&self.file_name)
    }

    pub fn part_path(&self) -> PathBuf {
        if let Some(ref t) = self.temp_dir {
            let by_id = t.join(format!("{}.fluxa.part", self.id));
            if by_id.exists() {
                return by_id;
            }
            let legacy_part = part_file_path(&self.final_path());
            if legacy_part.exists() {
                return legacy_part;
            }
            by_id
        } else {
            part_file_path(&self.final_path())
        }
    }
}

#[derive(Clone)]
pub struct JobControlHandle {
    paused: Arc<AtomicBool>,
    cancelled: Arc<AtomicBool>,
    notify: Arc<Notify>,
}

impl Default for JobControlHandle {
    fn default() -> Self {
        Self::new()
    }
}

impl JobControlHandle {
    pub fn new() -> Self {
        Self {
            paused: Arc::new(AtomicBool::new(false)),
            cancelled: Arc::new(AtomicBool::new(false)),
            notify: Arc::new(Notify::new()),
        }
    }

    pub fn pause(&self) {
        self.paused.store(true, Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    /// Resolves immediately once the job is paused or cancelled (race-free against concurrent notify).
    pub async fn wait_for_stop(&self) {
        loop {
            let notified = self.notify.notified();
            if self.is_paused() || self.is_cancelled() {
                return;
            }
            notified.await;
        }
    }
}

#[derive(Debug, Clone)]
pub struct JobOutcome {
    pub final_path: PathBuf,
    pub total_bytes: u64,
    pub verified_checksum: Option<String>,
    pub segments: Vec<SegmentRecord>,
}

struct SharedSegmentState {
    segments: Vec<SegmentRecord>,
    active_by_idx: BTreeMap<u32, u64>,
    fatal_error: Option<FluxaError>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolvedProxyPolicy {
    /// Use reqwest's default system proxy behavior (`None` or `ProxyKind::System`).
    /// Never calls `.no_proxy()`.
    SystemDefault,
    /// Explicitly bypass all proxies (`ProxyKind::None`). Calls `.no_proxy()`.
    NoProxy,
    /// Route through an explicit HTTP/HTTPS/SOCKS5 proxy URL with optional basic auth.
    Custom {
        url: String,
        auth: Option<(String, String)>,
    },
}

/// Resolves an optional `ProxyConfig` into a concrete `ResolvedProxyPolicy`:
/// - `None` or `Some(ProxyKind::System)` -> `ResolvedProxyPolicy::SystemDefault`
/// - `Some(ProxyKind::None)` -> `ResolvedProxyPolicy::NoProxy`
/// - `Some(ProxyKind::Http | Https | Socks5)` with URL -> `ResolvedProxyPolicy::Custom`
pub fn resolve_proxy_policy(proxy: Option<&ProxyConfig>) -> ResolvedProxyPolicy {
    match proxy {
        None => ResolvedProxyPolicy::SystemDefault,
        Some(proxy_cfg) => match proxy_cfg.kind {
            ProxyKind::System => ResolvedProxyPolicy::SystemDefault,
            ProxyKind::None => ResolvedProxyPolicy::NoProxy,
            ProxyKind::Http | ProxyKind::Https | ProxyKind::Socks5 => {
                if let Some(ref proxy_url) = proxy_cfg.url {
                    let trimmed = proxy_url.trim();
                    if !trimmed.is_empty() {
                        let auth = match (&proxy_cfg.username, &proxy_cfg.password) {
                            (Some(u), Some(pw)) if !u.is_empty() => Some((u.clone(), pw.clone())),
                            _ => None,
                        };
                        return ResolvedProxyPolicy::Custom {
                            url: trimmed.to_string(),
                            auth,
                        };
                    }
                }
                ResolvedProxyPolicy::SystemDefault
            }
        },
    }
}

#[derive(Debug, Clone, Default)]
pub struct HttpClientOptions<'a> {
    pub headers: Option<&'a BTreeMap<String, String>>,
    pub cookies: Option<&'a str>,
    pub referer: Option<&'a str>,
    pub user_agent: Option<&'a str>,
    pub http1_only: bool,
    pub max_idle_per_host: Option<usize>,
    pub connect_timeout: Option<Duration>,
    pub timeout: Option<Duration>,
    pub redirect_limit: Option<usize>,
    pub ignore_tls_errors: bool,
    pub no_gzip: bool,
}

/// Shared HTTP client builder used across downloader, prober, HLS/media, torrent web-seeds, and site grabber.
/// Applies consistent proxy resolution:
/// - `None` or `ProxyKind::System` -> system default (never calls `.no_proxy()`)
/// - `ProxyKind::None` -> `.no_proxy()`
/// - `ProxyKind::Http | Https | Socks5` -> `.proxy(...)` with optional basic auth
pub fn build_http_client(
    proxy: Option<&ProxyConfig>,
    opts: HttpClientOptions<'_>,
) -> FluxaResult<reqwest::Client> {
    build_http_client_with_redirect_policy(proxy, opts, None)
}

/// Builds a `reqwest::Client` using Fluxa's shared proxy/header/TLS configuration plus an
/// optional custom `reqwest::redirect::Policy` (used by Site Grabber to enforce SSRF and
/// `same_domain_only` policies on every redirect hop).
pub fn build_http_client_with_redirect_policy(
    proxy: Option<&ProxyConfig>,
    opts: HttpClientOptions<'_>,
    custom_redirect: Option<reqwest::redirect::Policy>,
) -> FluxaResult<reqwest::Client> {
    let mut headers = HeaderMap::new();
    if let Some(hdr_map) = opts.headers {
        for (k, v) in hdr_map {
            if let (Ok(name), Ok(val)) = (
                HeaderName::from_bytes(k.as_bytes()),
                HeaderValue::from_str(v),
            ) {
                headers.insert(name, val);
            }
        }
    }
    if let Some(referer) = opts.referer {
        if let Ok(val) = HeaderValue::from_str(referer) {
            headers.insert(reqwest::header::REFERER, val);
        }
    }
    if let Some(cookies) = opts.cookies {
        if !cookies.is_empty() {
            if let Ok(val) = HeaderValue::from_str(cookies) {
                headers.insert(reqwest::header::COOKIE, val);
            }
        }
    }

    let mut builder = reqwest::Client::builder()
        .user_agent(opts.user_agent.unwrap_or(DEFAULT_USER_AGENT))
        .default_headers(headers)
        .danger_accept_invalid_certs(opts.ignore_tls_errors);

    if opts.http1_only {
        builder = builder.http1_only();
    }
    if opts.no_gzip {
        builder = builder.no_gzip();
    }
    if let Some(idle) = opts.max_idle_per_host {
        builder = builder.pool_max_idle_per_host(idle);
    }
    if let Some(ct) = opts.connect_timeout {
        builder = builder.connect_timeout(ct);
    }
    if let Some(t) = opts.timeout {
        builder = builder.timeout(t);
    }
    if let Some(policy) = custom_redirect {
        builder = builder.redirect(policy);
    } else if let Some(hops) = opts.redirect_limit {
        builder = builder.redirect(reqwest::redirect::Policy::limited(hops));
    }

    match resolve_proxy_policy(proxy) {
        ResolvedProxyPolicy::SystemDefault => {}
        ResolvedProxyPolicy::NoProxy => {
            builder = builder.no_proxy();
        }
        ResolvedProxyPolicy::Custom { url, auth } => {
            let mut p = reqwest::Proxy::all(&url)
                .map_err(|e| FluxaError::Network(format!("Invalid proxy: {e}")))?;
            if let Some((u, pw)) = auth {
                p = p.basic_auth(&u, &pw);
            }
            builder = builder.proxy(p);
        }
    }

    builder
        .build()
        .map_err(|e| FluxaError::Network(e.to_string()))
}

fn build_job_http_client(cfg: &EngineJobConfig) -> FluxaResult<reqwest::Client> {
    build_http_client(
        cfg.proxy.as_ref(),
        HttpClientOptions {
            headers: Some(&cfg.headers),
            cookies: cfg.cookies.as_deref(),
            referer: cfg.referer.as_deref(),
            user_agent: cfg.user_agent.as_deref(),
            http1_only: true,
            max_idle_per_host: Some(cfg.max_connections.max(8) as usize),
            connect_timeout: Some(Duration::from_secs(15)),
            ignore_tls_errors: cfg.ignore_tls_errors,
            no_gzip: true,
            ..HttpClientOptions::default()
        },
    )
}

type PersistCb = Arc<Mutex<Box<dyn FnMut(&[SegmentRecord]) + Send>>>;
type ProgressCb = Arc<Mutex<Box<dyn FnMut(&'static str, u64, u64, Vec<SegmentView>) + Send>>>;

/// Runs a download job (segmented, single-stream, or chunked) to completion or pause.
/// Persists segment state via `on_state_persist` on flush ticks and on pause/finish.
pub async fn run_http_download_job<FProgress, FPersist>(
    cfg: EngineJobConfig,
    existing_segments: Option<Vec<SegmentRecord>>,
    limiter: HierarchicalLimiter,
    control: JobControlHandle,
    mut on_progress: FProgress,
    on_state_persist: FPersist,
) -> FluxaResult<JobOutcome>
where
    FProgress: FnMut(&'static str, u64, u64, Vec<SegmentView>) + Send + 'static,
    FPersist: FnMut(&[SegmentRecord]) + Send + 'static,
{
    let part_path = cfg.part_path();
    let final_path = cfg.final_path();
    let persist_cb: PersistCb = Arc::new(Mutex::new(Box::new(on_state_persist)));

    // Non-segmented or unknown-size fallback
    if cfg.mode != StreamMode::Segmented || cfg.total_size.unwrap_or(0) == 0 {
        return run_single_stream_job(
            cfg,
            limiter,
            control,
            &mut on_progress,
            &persist_cb,
        )
        .await;
    }

    let progress_cb: ProgressCb = Arc::new(Mutex::new(Box::new(on_progress)));

    let total_size = cfg.total_size.unwrap();
    let part_existed_before_open = part_path.exists();
    let writer = PositionalFileWriter::open_or_create(&part_path, Some(total_size))?;

    let initial_segments = match existing_segments {
        Some(segs) if !segs.is_empty() && part_existed_before_open => segs,
        _ => plan_initial_segments(&cfg.id, total_size, cfg.max_connections),
    };
    (persist_cb.lock())(&initial_segments);

    let state = Arc::new(Mutex::new(SharedSegmentState {
        segments: initial_segments,
        active_by_idx: BTreeMap::new(),
        fatal_error: None,
    }));

    let mut all_urls = vec![cfg.url.clone()];
    for m in &cfg.mirrors {
        if !m.is_empty() && !all_urls.contains(m) {
            all_urls.push(m.clone());
        }
    }
    let all_urls = Arc::new(all_urls);

    let worker_count = (cfg.max_connections.clamp(1, 32)) as usize;
    let bytes_since_tick = Arc::new(AtomicU64::new(0));
    let done_flag = Arc::new(AtomicBool::new(false));

    // Telemetry & persistence ticker
    let state_for_ticker = Arc::clone(&state);
    let bytes_for_ticker = Arc::clone(&bytes_since_tick);
    let done_for_ticker = Arc::clone(&done_flag);
    let ctrl_for_ticker = control.clone();
    let persist_for_ticker = Arc::clone(&persist_cb);
    let progress_for_ticker = Arc::clone(&progress_cb);

    let ticker_handle = tokio::spawn(async move {
        let mut history: std::collections::VecDeque<(Instant, u64)> =
            std::collections::VecDeque::new();
        let mut window_bytes = 0u64;

        while !done_for_ticker.load(Ordering::SeqCst)
            && !ctrl_for_ticker.is_paused()
            && !ctrl_for_ticker.is_cancelled()
        {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(100)) => {}
                _ = ctrl_for_ticker.wait_for_stop() => break,
            }
            let now = Instant::now();
            let delta = bytes_for_ticker.swap(0, Ordering::SeqCst);

            history.push_back((now, delta));
            window_bytes += delta;

            let cutoff = now.checked_sub(Duration::from_millis(2000)).unwrap_or(now);
            while let Some(&(t, b)) = history.front() {
                if t < cutoff && history.len() > 1 {
                    window_bytes = window_bytes.saturating_sub(b);
                    history.pop_front();
                } else {
                    break;
                }
            }

            let window_duration = if let Some(&(first_t, _)) = history.front() {
                now.duration_since(first_t).as_secs_f64().max(0.1)
            } else {
                0.1
            };

            let speed_bps = ((window_bytes as f64) / window_duration) as u64;

            let (total_downloaded, views, snapshot_for_db) = {
                let guard = state_for_ticker.lock();
                let total_dl: u64 = guard.segments.iter().map(|s| s.downloaded).sum();
                let views: Vec<SegmentView> = guard
                    .segments
                    .iter()
                    .map(|s| SegmentView {
                        idx: s.idx,
                        start: s.start,
                        end: s.end,
                        downloaded: s.downloaded,
                        active: guard.active_by_idx.contains_key(&s.idx),
                        speed_bps: guard.active_by_idx.get(&s.idx).copied().unwrap_or(0),
                    })
                    .collect();
                (total_dl, views, guard.segments.clone())
            };

            (persist_for_ticker.lock())(&snapshot_for_db);
            (progress_for_ticker.lock())("ticker", total_downloaded, speed_bps, views);
        }
        let final_segs = state_for_ticker.lock().segments.clone();
        (persist_for_ticker.lock())(&final_segs);
    });

    let mut handles = Vec::with_capacity(worker_count);
    for worker_id in 0..worker_count {
        let cfg_w = cfg.clone();
        let writer_w = writer.clone();
        let state_w = Arc::clone(&state);
        let limiter_w = limiter.clone();
        let ctrl_w = control.clone();
        let urls_w = Arc::clone(&all_urls);
        let bytes_w = Arc::clone(&bytes_since_tick);
        let persist_w = Arc::clone(&persist_cb);
        let progress_w = Arc::clone(&progress_cb);

        handles.push(tokio::spawn(async move {
            worker_loop(
                worker_id,
                cfg_w,
                writer_w,
                state_w,
                limiter_w,
                ctrl_w,
                urls_w,
                bytes_w,
                persist_w,
                progress_w,
            )
            .await;
        }));
    }

    for h in handles {
        let _ = h.await;
    }
    done_flag.store(true, Ordering::SeqCst);
    let _ = ticker_handle.await;

    let (segments_snapshot, fatal_err) = {
        let mut guard = state.lock();
        (guard.segments.clone(), guard.fatal_error.take())
    };
    (persist_cb.lock())(&segments_snapshot);

    if control.is_cancelled() {
        drop(writer);
        return Err(FluxaError::Cancelled);
    }

    if let Some(err) = fatal_err {
        drop(writer);
        return Err(err);
    }

    if control.is_paused() {
        drop(writer);
        return Ok(JobOutcome {
            final_path,
            total_bytes: segments_snapshot.iter().map(|s| s.downloaded).sum(),
            verified_checksum: None,
            segments: segments_snapshot,
        });
    }

    // Verify all segments completed
    let all_done = segments_snapshot.iter().all(|s| s.is_complete());
    if !all_done {
        return Err(FluxaError::Network(
            "One or more segments stopped before completion".into(),
        ));
    }

    // Sync & verify checksum on `.fluxa-part` BEFORE finalizing to `final_path`
    // so a checksum mismatch never leaves a corrupt file at `final_path`.
    writer.sync_all()?;

    let verified_checksum = if let Some(algo) = cfg.checksum_algo {
        if let Some(ref expected) = cfg.expected_checksum {
            Some(verify_file_checksum(&part_path, algo, expected)?)
        } else {
            Some(crate::checksum::compute_file_checksum(&part_path, algo)?)
        }
    } else {
        None
    };

    writer.finalize_to(&final_path)?;

    if cfg.write_motw {
        let _ = write_mark_of_the_web(&final_path, &cfg.url, cfg.referer.as_deref());
    }

    Ok(JobOutcome {
        final_path,
        total_bytes: total_size,
        verified_checksum,
        segments: segments_snapshot,
    })
}

#[allow(clippy::too_many_arguments)]
async fn worker_loop(
    worker_id: usize,
    cfg: EngineJobConfig,
    writer: PositionalFileWriter,
    state: Arc<Mutex<SharedSegmentState>>,
    limiter: HierarchicalLimiter,
    control: JobControlHandle,
    urls: Arc<Vec<String>>,
    bytes_counter: Arc<AtomicU64>,
    persist_cb: PersistCb,
    progress_cb: ProgressCb,
) {
    let client = match build_job_http_client(&cfg) {
        Ok(c) => c,
        Err(err) => {
            let mut guard = state.lock();
            if guard.fatal_error.is_none() {
                guard.fatal_error = Some(err);
            }
            return;
        }
    };

    let mut mirror_cursor = worker_id % urls.len();

    loop {
        if control.is_paused() || control.is_cancelled() {
            return;
        }

        // Acquire an idle incomplete segment, or dynamically split the largest active segment!
        let claimed_idx: Option<u32> = {
            let mut guard = state.lock();
            if guard.fatal_error.is_some() {
                return;
            }

            let idle = guard
                .segments
                .iter()
                .find(|s| !s.is_complete() && !guard.active_by_idx.contains_key(&s.idx))
                .map(|s| s.idx);

            let seg_idx = match idle {
                Some(idx) => Some(idx),
                None => try_split_largest_segment(&mut guard.segments, MIN_SPLIT_SIZE),
            };

            if let Some(idx) = seg_idx {
                guard.active_by_idx.insert(idx, 0);
            }
            seg_idx
        };

        let Some(seg_idx) = claimed_idx else {
            return;
        };

        let mut retries = 0u8;
        let max_retries = cfg.max_segment_retries.max(4);

        loop {
            if control.is_paused() || control.is_cancelled() {
                state.lock().active_by_idx.remove(&seg_idx);
                return;
            }

            let (req_start, req_end) = {
                let guard = state.lock();
                if guard.fatal_error.is_some() {
                    return;
                }
                let Some(seg) = guard.segments.iter().find(|s| s.idx == seg_idx) else {
                    break;
                };
                if seg.is_complete() {
                    break;
                }
                (seg.next_offset(), seg.end)
            };

            let target_url = &urls[mirror_cursor % urls.len()];
            let res = download_segment_attempt(
                &client,
                &cfg,
                target_url,
                seg_idx,
                req_start,
                req_end,
                &writer,
                &state,
                &limiter,
                &control,
                &bytes_counter,
                &persist_cb,
                &progress_cb,
            )
            .await;

            match res {
                Ok(()) => break,
                Err(FluxaError::Cancelled) => {
                    state.lock().active_by_idx.remove(&seg_idx);
                    return;
                }
                Err(err) if err.is_non_retryable() => {
                    // If alternate mirrors are configured and this is an HTTP status error on one mirror,
                    // try the remaining mirrors before failing permanently.
                    let can_try_mirror = matches!(err, FluxaError::HttpStatus { .. })
                        && urls.len() > 1
                        && (retries as usize) + 1 < urls.len();
                    if can_try_mirror {
                        retries += 1;
                        mirror_cursor = mirror_cursor.wrapping_add(1);
                        continue;
                    }
                    let mut guard = state.lock();
                    guard.active_by_idx.remove(&seg_idx);
                    if guard.fatal_error.is_none() {
                        guard.fatal_error = Some(err);
                    }
                    return;
                }
                Err(transient_err) => {
                    retries += 1;
                    mirror_cursor = mirror_cursor.wrapping_add(1);
                    if retries > max_retries {
                        let mut guard = state.lock();
                        guard.active_by_idx.remove(&seg_idx);
                        if guard.fatal_error.is_none() {
                            guard.fatal_error = Some(transient_err);
                        }
                        return;
                    }
                    // Exponential backoff with jitter (Blueprint §4.4), interruptible by pause/cancel
                    let base_ms = 60u64.saturating_mul(1u64 << retries.min(5));
                    let jitter_ms = fastrand::u64(0..=40);
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_millis(base_ms + jitter_ms)) => {}
                        _ = control.wait_for_stop() => {
                            state.lock().active_by_idx.remove(&seg_idx);
                            return;
                        }
                    }
                }
            }
        }

        state.lock().active_by_idx.remove(&seg_idx);
    }
}

#[allow(clippy::too_many_arguments)]
async fn download_segment_attempt(
    client: &reqwest::Client,
    cfg: &EngineJobConfig,
    target_url: &str,
    seg_idx: u32,
    initial_offset: u64,
    initial_end: u64,
    writer: &PositionalFileWriter,
    state: &Arc<Mutex<SharedSegmentState>>,
    limiter: &HierarchicalLimiter,
    control: &JobControlHandle,
    bytes_counter: &Arc<AtomicU64>,
    persist_cb: &PersistCb,
    progress_cb: &ProgressCb,
) -> FluxaResult<()> {
    let mut req = client
        .get(target_url)
        .header(
            reqwest::header::RANGE,
            format!("bytes={initial_offset}-{initial_end}"),
        );

    if let Some(ref auth) = cfg.auth {
        req = req.basic_auth(&auth.username, Some(&auth.password));
    }
    let mut sent_if_range = false;
    if initial_offset > 0 {
        if let Some(ref etag) = cfg.etag {
            req = req.header(reqwest::header::IF_RANGE, etag);
            sent_if_range = true;
        } else if let Some(ref lm) = cfg.last_modified {
            req = req.header(reqwest::header::IF_RANGE, lm);
            sent_if_range = true;
        }
    }

    let response_timeout = cfg.chunk_stall_timeout.unwrap_or(Duration::from_secs(30));
    let resp = tokio::select! {
        res = tokio::time::timeout(response_timeout, req.send()) => {
            res.map_err(|_| FluxaError::Network(format!("Segment {seg_idx} timed out waiting for HTTP headers")))?
                .map_err(|e| FluxaError::Network(format!("{e} (source: {:?})", std::error::Error::source(&e))))?
        }
        _ = control.wait_for_stop() => {
            return if control.is_cancelled() {
                Err(FluxaError::Cancelled)
            } else {
                Ok(())
            };
        }
    };

    let status = resp.status();
    if status == reqwest::StatusCode::FORBIDDEN || status == reqwest::StatusCode::GONE {
        return Err(FluxaError::LinkExpired {
            status: status.as_u16(),
            url: target_url.to_string(),
        });
    }
    if status == reqwest::StatusCode::PRECONDITION_FAILED {
        let actual = resp
            .headers()
            .get(reqwest::header::ETAG)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("unknown")
            .to_string();
        return Err(FluxaError::RemoteFileChanged {
            expected: cfg.etag.clone().unwrap_or_default(),
            actual,
        });
    }
    if status == reqwest::StatusCode::OK && initial_offset > 0 {
        // RFC 9110 §13.1.5: A server returning 200 OK to a non-zero Range request is sending
        // bytes starting from 0, NOT `initial_offset`. Writing them at `initial_offset` would
        // silently corrupt the file.
        if sent_if_range {
            let actual = resp
                .headers()
                .get(reqwest::header::ETAG)
                .or_else(|| resp.headers().get(reqwest::header::LAST_MODIFIED))
                .and_then(|v| v.to_str().ok())
                .unwrap_or("200 OK (If-Range mismatch)")
                .to_string();
            return Err(FluxaError::RemoteFileChanged {
                expected: cfg
                    .etag
                    .clone()
                    .or_else(|| cfg.last_modified.clone())
                    .unwrap_or_default(),
                actual,
            });
        }
        return Err(FluxaError::HttpStatus {
            status: 416,
            message: format!(
                "Server ignored Range header (returned 200 OK for byte offset {initial_offset})"
            ),
        });
    }
    if status == reqwest::StatusCode::PARTIAL_CONTENT {
        if let Some(cr) = resp
            .headers()
            .get(reqwest::header::CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
        {
            if let Some(start_str) = cr
                .strip_prefix("bytes ")
                .or_else(|| cr.strip_prefix("BYTES "))
                .and_then(|rest| rest.split('-').next())
            {
                if let Ok(actual_start) = start_str.trim().parse::<u64>() {
                    if actual_start != initial_offset {
                        return Err(FluxaError::HttpStatus {
                            status: 416,
                            message: format!(
                                "Segment {seg_idx} Content-Range start mismatch: expected {initial_offset}, got {actual_start}"
                            ),
                        });
                    }
                }
            }
        }
    }
    if status != reqwest::StatusCode::PARTIAL_CONTENT && status != reqwest::StatusCode::OK {
        return Err(FluxaError::HttpStatus {
            status: status.as_u16(),
            message: format!("Segment {seg_idx} HTTP {status}"),
        });
    }

    // Validate ETag / Last-Modified if present
    if let Some(ref expected_etag) = cfg.etag {
        if let Some(actual_etag) = resp
            .headers()
            .get(reqwest::header::ETAG)
            .and_then(|v| v.to_str().ok())
        {
            if actual_etag != expected_etag {
                return Err(FluxaError::RemoteFileChanged {
                    expected: expected_etag.clone(),
                    actual: actual_etag.to_string(),
                });
            }
        }
    }
    if let Some(ref expected_lm) = cfg.last_modified {
        if let Some(actual_lm) = resp
            .headers()
            .get(reqwest::header::LAST_MODIFIED)
            .and_then(|v| v.to_str().ok())
        {
            if actual_lm != expected_lm {
                return Err(FluxaError::RemoteFileChanged {
                    expected: expected_lm.clone(),
                    actual: actual_lm.to_string(),
                });
            }
        }
    }

    let mut write_buf =
        SegmentWriteBuffer::new(writer.clone(), initial_offset, CRASH_SAFE_FLUSH_BYTES);
    let mut stream = resp.bytes_stream();
    let mut cursor = initial_offset;
    let mut window_start = Instant::now();
    let mut window_bytes = 0u64;
    let stall_timeout = cfg.chunk_stall_timeout.unwrap_or(Duration::from_secs(30));

    'stream: loop {
        let chunk_res = tokio::select! {
            next_res = tokio::time::timeout(stall_timeout, stream.next()) => {
                match next_res {
                    Ok(Some(res)) => res,
                    Ok(None) => break 'stream,
                    Err(_) => {
                        write_buf.flush()?;
                        sync_flushed_progress(
                            state,
                            persist_cb,
                            progress_cb,
                            seg_idx,
                            write_buf.flushed_offset(),
                            None,
                            true,
                        );
                        return Err(FluxaError::Network(format!(
                            "Segment {seg_idx} stalled: no data received for {:?}",
                            stall_timeout
                        )));
                    }
                }
            }
            _ = control.wait_for_stop() => {
                write_buf.flush()?;
                sync_flushed_progress(
                    state,
                    persist_cb,
                    progress_cb,
                    seg_idx,
                    write_buf.flushed_offset(),
                    None,
                    true,
                );
                return if control.is_cancelled() {
                    Err(FluxaError::Cancelled)
                } else {
                    Ok(())
                };
            }
        };

        if control.is_cancelled() {
            write_buf.flush()?;
            sync_flushed_progress(
                state,
                persist_cb,
                progress_cb,
                seg_idx,
                write_buf.flushed_offset(),
                None,
                true,
            );
            return Err(FluxaError::Cancelled);
        }
        if control.is_paused() || state.lock().fatal_error.is_some() {
            write_buf.flush()?;
            sync_flushed_progress(
                state,
                persist_cb,
                progress_cb,
                seg_idx,
                write_buf.flushed_offset(),
                None,
                true,
            );
            return Ok(());
        }

        let chunk = chunk_res.map_err(|e| FluxaError::Network(e.to_string()))?;
        if chunk.is_empty() {
            continue;
        }

        for sub in chunk.chunks(32 * 1024) {
            if control.is_cancelled() {
                write_buf.flush()?;
                sync_flushed_progress(
                    state,
                    persist_cb,
                    progress_cb,
                    seg_idx,
                    write_buf.flushed_offset(),
                    None,
                    true,
                );
                return Err(FluxaError::Cancelled);
            }
            if control.is_paused() || state.lock().fatal_error.is_some() {
                write_buf.flush()?;
                sync_flushed_progress(
                    state,
                    persist_cb,
                    progress_cb,
                    seg_idx,
                    write_buf.flushed_offset(),
                    None,
                    true,
                );
                return Ok(());
            }

            // Check current dynamic `end` of this segment (another worker may have stolen the second half!)
            let current_end = {
                let guard = state.lock();
                guard
                    .segments
                    .iter()
                    .find(|s| s.idx == seg_idx)
                    .map(|s| s.end)
                    .unwrap_or(initial_end)
            };

            if cursor > current_end {
                break 'stream;
            }

            let usable = clamp_chunk_to_segment(sub.len(), cursor, current_end);
            tokio::select! {
                _ = limiter.acquire(usable) => {}
                _ = control.wait_for_stop() => {
                    write_buf.flush()?;
                    sync_flushed_progress(
                        state,
                        persist_cb,
                        progress_cb,
                        seg_idx,
                        write_buf.flushed_offset(),
                        None,
                        true,
                    );
                    return if control.is_cancelled() {
                        Err(FluxaError::Cancelled)
                    } else {
                        Ok(())
                    };
                }
            }

            let prev_flushed = write_buf.flushed_offset();
            write_buf.push(&sub[..usable])?;
            cursor += usable as u64;
            if cursor > current_end {
                write_buf.flush()?;
            }
            let new_flushed = write_buf.flushed_offset();
            bytes_counter.fetch_add(usable as u64, Ordering::Relaxed);
            window_bytes += usable as u64;

            let elapsed = window_start.elapsed().as_secs_f64();
            let seg_speed = if elapsed >= 0.25 {
                let spd = ((window_bytes as f64) / elapsed) as u64;
                window_start = Instant::now();
                window_bytes = 0;
                Some(spd)
            } else {
                None
            };

            let flushed_advanced = new_flushed > prev_flushed;
            let reached_end = if flushed_advanced || seg_speed.is_some() || cursor > current_end {
                sync_flushed_progress(
                    state,
                    persist_cb,
                    progress_cb,
                    seg_idx,
                    new_flushed,
                    seg_speed,
                    flushed_advanced,
                )
            } else {
                false
            };

            if reached_end || cursor > current_end {
                break 'stream;
            }
        }
    }

    write_buf.flush()?;
    sync_flushed_progress(
        state,
        persist_cb,
        progress_cb,
        seg_idx,
        write_buf.flushed_offset(),
        None,
        true,
    );

    let is_complete = {
        let guard = state.lock();
        guard
            .segments
            .iter()
            .find(|s| s.idx == seg_idx)
            .map(|s| s.is_complete())
            .unwrap_or(true)
    };

    if !is_complete
        && !control.is_paused()
        && !control.is_cancelled()
        && state.lock().fatal_error.is_none()
    {
        return Err(FluxaError::Network(format!(
            "Segment {seg_idx} stream ended early at offset {cursor}"
        )));
    }

    Ok(())
}

fn sync_flushed_progress(
    state: &Arc<Mutex<SharedSegmentState>>,
    persist_cb: &PersistCb,
    _progress_cb: &ProgressCb,
    seg_idx: u32,
    flushed_offset: u64,
    seg_speed: Option<u64>,
    should_persist: bool,
) -> bool {
    let (reached_end, snapshot) = {
        let mut guard = state.lock();
        if let Some(spd) = seg_speed {
            guard.active_by_idx.insert(seg_idx, spd);
        }
        let done = if let Some(seg) = guard.segments.iter_mut().find(|s| s.idx == seg_idx) {
            let new_dl = flushed_offset.saturating_sub(seg.start).min(seg.total_len());
            seg.downloaded = new_dl;
            flushed_offset > seg.end
        } else {
            true
        };
        let snap = if should_persist {
            Some(guard.segments.clone())
        } else {
            None
        };
        (done, snap)
    };
    if let Some(snapshot) = snapshot {
        (persist_cb.lock())(&snapshot);
    }
    reached_end
}

async fn run_single_stream_job<FProgress>(
    cfg: EngineJobConfig,
    limiter: HierarchicalLimiter,
    control: JobControlHandle,
    on_progress: &mut FProgress,
    persist_cb: &PersistCb,
) -> FluxaResult<JobOutcome>
where
    FProgress: FnMut(&'static str, u64, u64, Vec<SegmentView>),
{
    let part_path = cfg.part_path();
    let final_path = cfg.final_path();
    let writer = PositionalFileWriter::open_or_create(&part_path, cfg.total_size)?;
    let client = build_job_http_client(&cfg)?;

    let mut req = client.get(&cfg.url);
    if let Some(ref auth) = cfg.auth {
        req = req.basic_auth(&auth.username, Some(&auth.password));
    }

    let stall_timeout = cfg.chunk_stall_timeout.unwrap_or(Duration::from_secs(30));
    let resp = tokio::select! {
        res = tokio::time::timeout(stall_timeout, req.send()) => {
            res.map_err(|_| FluxaError::Network("Single stream timed out waiting for HTTP headers".into()))?
                .map_err(|e| FluxaError::Network(format!("{e} (source: {:?})", std::error::Error::source(&e))))?
        }
        _ = control.wait_for_stop() => {
            drop(writer);
            return if control.is_cancelled() {
                Err(FluxaError::Cancelled)
            } else {
                Ok(JobOutcome {
                    final_path,
                    total_bytes: 0,
                    verified_checksum: None,
                    segments: Vec::new(),
                })
            };
        }
    };

    let status = resp.status();
    if status == reqwest::StatusCode::FORBIDDEN || status == reqwest::StatusCode::GONE {
        return Err(FluxaError::LinkExpired {
            status: status.as_u16(),
            url: cfg.url.clone(),
        });
    }
    if !resp.status().is_success() {
        return Err(FluxaError::HttpStatus {
            status: resp.status().as_u16(),
            message: format!("HTTP {}", resp.status()),
        });
    }

    let mut write_buf = SegmentWriteBuffer::new(writer.clone(), 0, CRASH_SAFE_FLUSH_BYTES);
    let mut stream = resp.bytes_stream();
    let mut offset = 0u64;
    let mut history: std::collections::VecDeque<(Instant, u64)> =
        std::collections::VecDeque::new();
    let mut window_bytes = 0u64;
    let mut last_emit = Instant::now();
    let mut last_speed = 0u64;

    loop {
        let chunk_res = tokio::select! {
            next_res = tokio::time::timeout(stall_timeout, stream.next()) => {
                match next_res {
                    Ok(Some(res)) => res,
                    Ok(None) => break,
                    Err(_) => {
                        write_buf.flush()?;
                        return Err(FluxaError::Network(format!(
                            "Single stream stalled: no data received for {:?}",
                            stall_timeout
                        )));
                    }
                }
            }
            _ = control.wait_for_stop() => {
                write_buf.flush()?;
                if control.is_cancelled() {
                    return Err(FluxaError::Cancelled);
                }
                break;
            }
        };

        if control.is_cancelled() {
            write_buf.flush()?;
            return Err(FluxaError::Cancelled);
        }
        if control.is_paused() {
            write_buf.flush()?;
            break;
        }
        let chunk = chunk_res.map_err(|e| FluxaError::Network(e.to_string()))?;
        let chunk_len = chunk.len() as u64;
        tokio::select! {
            _ = limiter.acquire(chunk.len()) => {}
            _ = control.wait_for_stop() => {
                write_buf.flush()?;
                if control.is_cancelled() {
                    return Err(FluxaError::Cancelled);
                }
                break;
            }
        }
        write_buf.push(&chunk)?;
        offset += chunk_len;

        let now = Instant::now();
        history.push_back((now, chunk_len));
        window_bytes += chunk_len;

        let cutoff = now.checked_sub(Duration::from_millis(2000)).unwrap_or(now);
        while let Some(&(t, b)) = history.front() {
            if t < cutoff && history.len() > 1 {
                window_bytes = window_bytes.saturating_sub(b);
                history.pop_front();
            } else {
                break;
            }
        }

        let window_duration = if let Some(&(first_t, _)) = history.front() {
            now.duration_since(first_t).as_secs_f64().max(0.1)
        } else {
            0.1
        };
        let speed = ((window_bytes as f64) / window_duration) as u64;
        last_speed = speed;

        if now.duration_since(last_emit) >= Duration::from_millis(100) {
            last_emit = now;
            on_progress(
                "single_stream",
                offset,
                speed,
                vec![SegmentView {
                    idx: 0,
                    start: 0,
                    end: cfg.total_size.unwrap_or(offset).saturating_sub(1),
                    downloaded: offset,
                    active: true,
                    speed_bps: speed,
                }],
            );
        }
    }

    write_buf.flush()?;
    on_progress(
        "single_stream",
        offset,
        last_speed,
        vec![SegmentView {
            idx: 0,
            start: 0,
            end: cfg.total_size.unwrap_or(offset).saturating_sub(1),
            downloaded: offset,
            active: false,
            speed_bps: last_speed,
        }],
    );

    write_buf.flush()?;
    let seg_rec = vec![SegmentRecord {
        download_id: cfg.id.clone(),
        idx: 0,
        start: 0,
        end: offset.saturating_sub(1),
        downloaded: offset,
    }];
    (persist_cb.lock())(&seg_rec);

    if control.is_paused() {
        drop(write_buf);
        drop(writer);
        return Ok(JobOutcome {
            final_path,
            total_bytes: offset,
            verified_checksum: None,
            segments: seg_rec,
        });
    }

    drop(write_buf);
    // Truncate part file to exact bytes written so shorter resumed chunked streams never keep stale trailing bytes
    writer.set_len(offset)?;
    writer.sync_all()?;
    let verified_checksum = if let Some(algo) = cfg.checksum_algo {
        if let Some(ref expected) = cfg.expected_checksum {
            Some(verify_file_checksum(&part_path, algo, expected)?)
        } else {
            Some(crate::checksum::compute_file_checksum(&part_path, algo)?)
        }
    } else {
        None
    };
    writer.finalize_to(&final_path)?;

    if cfg.write_motw {
        let _ = write_mark_of_the_web(&final_path, &cfg.url, cfg.referer.as_deref());
    }

    Ok(JobOutcome {
        final_path,
        total_bytes: offset,
        verified_checksum,
        segments: seg_rec,
    })
}

fn clamp_chunk_to_segment(chunk_len: usize, cursor: u64, current_end: u64) -> usize {
    if cursor > current_end {
        return 0;
    }
    let remaining_in_segment = current_end - cursor + 1;
    (chunk_len as u64).min(remaining_in_segment) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::probe_url;
    use fluxa_testserver::{expected_sha256_for_size, TestServerHandle};
    use std::sync::atomic::Ordering;

    fn sample_cfg(
        id: &str,
        url: String,
        dir: PathBuf,
        size: Option<u64>,
        mode: StreamMode,
    ) -> EngineJobConfig {
        EngineJobConfig {
            id: id.into(),
            url,
            mirrors: Vec::new(),
            output_dir: dir,
            file_name: format!("{id}.bin"),
            total_size: size,
            mode,
            max_connections: 8,
            headers: BTreeMap::new(),
            cookies: None,
            referer: None,
            user_agent: None,
            auth: None,
            proxy: Some(ProxyConfig::none()),
            ignore_tls_errors: false,
            etag: size.map(|s| format!("\"etag-v1-{s}\"")),
            last_modified: None,
            checksum_algo: size.map(|_| ChecksumAlgo::Sha256),
            expected_checksum: size.map(expected_sha256_for_size),
            write_motw: true,
            max_segment_retries: 5,
            chunk_stall_timeout: None,
            temp_dir: None,
        }
    }

    #[tokio::test]
    async fn segmented_download_with_flaky_drops_truncations_and_503_matches_sha256() {
        let srv = TestServerHandle::start().await;
        srv.control.drop_first_n_ranges.store(4, Ordering::SeqCst);
        srv.control
            .truncate_first_n_ranges
            .store(2, Ordering::SeqCst);
        srv.control.transient_503_count.store(2, Ordering::SeqCst);

        let dir = tempfile::tempdir().unwrap();
        let size = 4 * 1024 * 1024 + 333; // ~4 MB with unaligned tail
        let cfg = sample_cfg(
            "flaky-job",
            srv.url(&format!("/flaky/{size}")),
            dir.path().to_path_buf(),
            Some(size),
            StreamMode::Segmented,
        );

        let outcome = run_http_download_job(
            cfg,
            None,
            HierarchicalLimiter::default(),
            JobControlHandle::new(),
            |_, _, _, _| {},
            |_| {},
        )
        .await
        .expect("download should succeed after exponential backoff retries");

        assert_eq!(outcome.total_bytes, size);
        assert_eq!(
            outcome.verified_checksum.as_deref(),
            Some(expected_sha256_for_size(size).as_str())
        );
    }

    #[tokio::test]
    async fn pause_and_resume_preserves_progress_and_validates_etag() {
        let srv = TestServerHandle::start().await;

        let dir = tempfile::tempdir().unwrap();
        let size = 2 * 1024 * 1024;
        let mut cfg = sample_cfg(
            "resume-job",
            srv.url(&format!("/mutable-etag/{size}")),
            dir.path().to_path_buf(),
            Some(size),
            StreamMode::Segmented,
        );
        cfg.max_connections = 4;

        let ctrl = JobControlHandle::new();
        let ctrl_pause = ctrl.clone();
        let throttled = HierarchicalLimiter::new(
            crate::limiter::TokenBucketLimiter::default(),
            Some(1_500_000),
        );

        let paused_outcome = run_http_download_job(
            cfg.clone(),
            None,
            throttled,
            ctrl,
            move |_, downloaded, _, _| {
                if downloaded >= 256 * 1024 {
                    ctrl_pause.pause();
                }
            },
            |_| {},
        )
        .await
        .unwrap();

        assert!(
            paused_outcome.total_bytes >= 256 * 1024 && paused_outcome.total_bytes < size,
            "expected partial progress on pause, got {}",
            paused_outcome.total_bytes
        );

        let final_outcome = run_http_download_job(
            cfg.clone(),
            Some(paused_outcome.segments.clone()),
            HierarchicalLimiter::default(),
            JobControlHandle::new(),
            |_, _, _, _| {},
            |_| {},
        )
        .await
        .unwrap();

        assert_eq!(
            final_outcome.verified_checksum.as_deref(),
            Some(expected_sha256_for_size(size).as_str())
        );
    }

    #[tokio::test]
    async fn kill_and_resume_from_persisted_segment_table_matches_sha256() {
        let srv = TestServerHandle::start().await;

        let dir = tempfile::tempdir().unwrap();
        let size = 3 * 1024 * 1024; // 3 MiB across 4 connections
        let mut cfg = sample_cfg(
            "kill-resume-job",
            srv.url(&format!("/range/{size}")),
            dir.path().to_path_buf(),
            Some(size),
            StreamMode::Segmented,
        );
        cfg.max_connections = 4;

        let persisted_table: Arc<Mutex<Vec<SegmentRecord>>> = Arc::new(Mutex::new(Vec::new()));
        let persisted_writer = Arc::clone(&persisted_table);

        let ctrl = JobControlHandle::new();
        let ctrl_kill = ctrl.clone();
        let throttled = HierarchicalLimiter::new(
            crate::limiter::TokenBucketLimiter::default(),
            Some(1_500_000),
        );

        let first_run = run_http_download_job(
            cfg.clone(),
            None,
            throttled,
            ctrl,
            move |_, downloaded, _, _| {
                if downloaded >= 512 * 1024 {
                    ctrl_kill.cancel();
                }
            },
            move |segs| {
                *persisted_writer.lock() = segs.to_vec();
            },
        )
        .await;
        assert!(matches!(first_run, Err(FluxaError::Cancelled)));

        let saved_segments = persisted_table.lock().clone();
        let saved_bytes: u64 = saved_segments.iter().map(|s| s.downloaded).sum();
        assert!(
            saved_bytes >= 512 * 1024 && saved_bytes < size,
            "expected partial progress persisted before kill, got {saved_bytes}"
        );
        assert!(
            cfg.part_path().exists(),
            ".fluxa-part file must remain on disk for resume"
        );

        // Resume from the persisted segment table
        let resumed_outcome = run_http_download_job(
            cfg.clone(),
            Some(saved_segments),
            HierarchicalLimiter::default(),
            JobControlHandle::new(),
            |_, _, _, _| {},
            |_| {},
        )
        .await
        .expect("resumed download must complete");

        assert_eq!(resumed_outcome.total_bytes, size);
        assert_eq!(
            resumed_outcome.verified_checksum.as_deref(),
            Some(expected_sha256_for_size(size).as_str())
        );
    }

    #[tokio::test]
    async fn etag_change_on_resume_is_detected_and_reported() {
        let srv = TestServerHandle::start().await;

        let dir = tempfile::tempdir().unwrap();
        let size = 2 * 1024 * 1024;
        let mut cfg = sample_cfg(
            "etag-change-job",
            srv.url(&format!("/mutable-etag/{size}")),
            dir.path().to_path_buf(),
            Some(size),
            StreamMode::Segmented,
        );
        cfg.max_connections = 4;

        let ctrl = JobControlHandle::new();
        let ctrl_pause = ctrl.clone();
        let throttled = HierarchicalLimiter::new(
            crate::limiter::TokenBucketLimiter::default(),
            Some(1_500_000),
        );

        let paused_outcome = run_http_download_job(
            cfg.clone(),
            None,
            throttled,
            ctrl,
            move |_, downloaded, _, _| {
                if downloaded >= 256 * 1024 {
                    ctrl_pause.pause();
                }
            },
            |_| {},
        )
        .await
        .unwrap();

        assert!(
            paused_outcome.total_bytes >= 256 * 1024 && paused_outcome.total_bytes < size,
            "expected partial progress before ETag mutation, got {}",
            paused_outcome.total_bytes
        );

        // Mutate the server's ETag while paused
        srv.control.etag_version.store(2, Ordering::SeqCst);

        let err = run_http_download_job(
            cfg,
            Some(paused_outcome.segments),
            HierarchicalLimiter::default(),
            JobControlHandle::new(),
            |_, _, _, _| {},
            |_| {},
        )
        .await
        .expect_err("must detect ETag mutation on resume");

        assert!(
            matches!(err, FluxaError::RemoteFileChanged { .. }),
            "expected RemoteFileChanged, got {err:?}"
        );
    }

    #[tokio::test]
    async fn detects_expired_link_403_mid_download_and_recovers_after_refresh() {
        let srv = TestServerHandle::start().await;
        // Allow the first 2 range requests to succeed; delay one worker by 100ms so the fast
        // worker finishes its 1 MiB half, dynamically splits the in-flight segment, and hits
        // 403 Forbidden on the 3rd range request while the download is mid-flight.
        srv.control.expire_after_n_ranges.store(2, Ordering::SeqCst);
        srv.control
            .slow_worker_once_delay_ms
            .store(100, Ordering::SeqCst);

        let dir = tempfile::tempdir().unwrap();
        let size = 2 * 1024 * 1024;
        let mut cfg = sample_cfg(
            "exp-job",
            srv.url(&format!("/expiring/{size}")),
            dir.path().to_path_buf(),
            Some(size),
            StreamMode::Segmented,
        );
        cfg.max_connections = 2;

        let persisted_table: Arc<Mutex<Vec<SegmentRecord>>> = Arc::new(Mutex::new(Vec::new()));
        let persisted_writer = Arc::clone(&persisted_table);

        let err = run_http_download_job(
            cfg.clone(),
            None,
            HierarchicalLimiter::default(),
            JobControlHandle::new(),
            |_, _, _, _| {},
            move |segs| {
                *persisted_writer.lock() = segs.to_vec();
            },
        )
        .await
        .unwrap_err();
        assert!(
            matches!(err, FluxaError::LinkExpired { status: 403, .. }),
            "expected LinkExpired 403, got {err:?}"
        );

        let saved_segments = persisted_table.lock().clone();
        let saved_bytes: u64 = saved_segments.iter().map(|s| s.downloaded).sum();
        assert!(
            saved_bytes > 0 && saved_bytes < size,
            "expected partial progress preserved on 403 link expiry, got {saved_bytes}"
        );
        assert!(
            cfg.part_path().exists(),
            ".fluxa-part must be preserved on 403 link expiry"
        );

        // Refresh the link with a valid session cookie and resume from the persisted segment table
        cfg.cookies = Some("session=valid".into());
        let ok = run_http_download_job(
            cfg,
            Some(saved_segments),
            HierarchicalLimiter::default(),
            JobControlHandle::new(),
            |_, _, _, _| {},
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(ok.total_bytes, size);
        assert_eq!(
            ok.verified_checksum.as_deref(),
            Some(expected_sha256_for_size(size).as_str())
        );
    }

    #[tokio::test]
    async fn server_without_range_support_falls_back_to_single_stream_and_completes() {
        let srv = TestServerHandle::start().await;
        let size = 512 * 1024 + 19;
        let url = srv.url(&format!("/norange/{size}"));
        let no_proxy = ProxyConfig::none();

        let probe = probe_url(&url, &BTreeMap::new(), None, None, None, Some(&no_proxy))
            .await
            .unwrap();
        assert!(!probe.accept_ranges);
        assert_eq!(probe.mode, StreamMode::Single);

        let dir = tempfile::tempdir().unwrap();
        let cfg = sample_cfg(
            "norange-job",
            url,
            dir.path().to_path_buf(),
            probe.size,
            probe.mode,
        );

        let outcome = run_http_download_job(
            cfg,
            None,
            HierarchicalLimiter::default(),
            JobControlHandle::new(),
            |_, _, _, _| {},
            |_| {},
        )
        .await
        .unwrap();

        assert_eq!(outcome.total_bytes, size);
        assert_eq!(
            outcome.verified_checksum.as_deref(),
            Some(expected_sha256_for_size(size).as_str())
        );
    }

    #[test]
    fn proxy_decision_logic_never_disables_proxy_for_none_or_system() {
        // (3) proxy None or ProxyKind::System must NOT call no_proxy (resolved to SystemDefault)
        assert_eq!(
            resolve_proxy_policy(None),
            ResolvedProxyPolicy::SystemDefault
        );
        assert_eq!(
            resolve_proxy_policy(Some(&ProxyConfig::default())),
            ResolvedProxyPolicy::SystemDefault
        );
        assert_eq!(
            resolve_proxy_policy(Some(&ProxyConfig {
                kind: ProxyKind::System,
                url: Some("http://127.0.0.1:8888".into()),
                username: None,
                password: None,
            })),
            ResolvedProxyPolicy::SystemDefault
        );

        // ProxyKind::None explicitly resolves to NoProxy
        assert_eq!(
            resolve_proxy_policy(Some(&ProxyConfig::none())),
            ResolvedProxyPolicy::NoProxy
        );

        // Custom HTTP/HTTPS/SOCKS5 proxy resolves to Custom with optional basic auth
        assert_eq!(
            resolve_proxy_policy(Some(&ProxyConfig {
                kind: ProxyKind::Http,
                url: Some("http://127.0.0.1:8080".into()),
                username: Some("alice".into()),
                password: Some("secret".into()),
            })),
            ResolvedProxyPolicy::Custom {
                url: "http://127.0.0.1:8080".into(),
                auth: Some(("alice".into(), "secret".into())),
            }
        );
    }

    #[tokio::test]
    async fn custom_http_proxy_routes_requests_through_testserver_proxy_and_records_target() {
        let origin_srv = TestServerHandle::start().await;
        let proxy_srv = TestServerHandle::start().await;

        let size = 64 * 1024;
        let target_url = origin_srv.url(&format!("/range/{size}"));
        let custom_proxy = ProxyConfig {
            kind: ProxyKind::Http,
            url: Some(format!("http://{}", proxy_srv.addr)),
            username: Some("proxyuser".into()),
            password: Some("proxypass".into()),
        };

        let probe = probe_url(&target_url, &BTreeMap::new(), None, None, None, Some(&custom_proxy))
            .await
            .expect("probe through custom proxy must succeed");
        assert_eq!(probe.size, Some(size));

        let dir = tempfile::tempdir().unwrap();
        let mut cfg = sample_cfg(
            "proxied-job",
            target_url.clone(),
            dir.path().to_path_buf(),
            Some(size),
            StreamMode::Segmented,
        );
        cfg.max_connections = 2;
        cfg.proxy = Some(custom_proxy);

        let outcome = run_http_download_job(
            cfg,
            None,
            HierarchicalLimiter::default(),
            JobControlHandle::new(),
            |_, _, _, _| {},
            |_| {},
        )
        .await
        .expect("download through custom proxy must succeed");

        assert_eq!(outcome.total_bytes, size);
        assert_eq!(
            outcome.verified_checksum.as_deref(),
            Some(expected_sha256_for_size(size).as_str())
        );

        // Verify the custom proxy server received and recorded the proxied requests,
        // and the origin server was never contacted directly.
        assert!(
            proxy_srv.control.proxy_requests.load(Ordering::SeqCst) > 0,
            "expected proxy_srv to record proxied requests"
        );
        assert_eq!(
            origin_srv.control.total_requests.load(Ordering::SeqCst),
            0,
            "origin server must not receive direct requests when custom proxy is configured"
        );
        let recorded_targets = proxy_srv.control.proxy_targets.lock().unwrap().clone();
        assert!(
            recorded_targets.iter().any(|u| u.contains("/range/65536")),
            "expected proxy to record target URL, got {recorded_targets:?}"
        );
        let recorded_auth = proxy_srv.control.proxy_auth_headers.lock().unwrap().clone();
        assert!(
            recorded_auth.iter().any(|a| a.starts_with("Basic ")),
            "expected Proxy-Authorization Basic header to be sent to proxy, got {recorded_auth:?}"
        );
    }

    #[tokio::test]
    async fn proxy_kind_none_bypasses_configured_proxy_url() {
        let origin_srv = TestServerHandle::start().await;
        let proxy_srv = TestServerHandle::start().await;

        let size = 64 * 1024;
        let target_url = origin_srv.url(&format!("/range/{size}"));
        // Even with a proxy URL present in the config struct, ProxyKind::None must bypass it.
        let bypass_proxy = ProxyConfig {
            kind: ProxyKind::None,
            url: Some(format!("http://{}", proxy_srv.addr)),
            username: None,
            password: None,
        };

        let probe = probe_url(&target_url, &BTreeMap::new(), None, None, None, Some(&bypass_proxy))
            .await
            .expect("probe with ProxyKind::None must succeed");
        assert_eq!(probe.size, Some(size));

        let dir = tempfile::tempdir().unwrap();
        let mut cfg = sample_cfg(
            "bypass-proxy-job",
            target_url,
            dir.path().to_path_buf(),
            Some(size),
            StreamMode::Segmented,
        );
        cfg.max_connections = 2;
        cfg.proxy = Some(bypass_proxy);

        let outcome = run_http_download_job(
            cfg,
            None,
            HierarchicalLimiter::default(),
            JobControlHandle::new(),
            |_, _, _, _| {},
            |_| {},
        )
        .await
        .expect("download with ProxyKind::None must succeed");

        assert_eq!(outcome.total_bytes, size);
        assert_eq!(
            proxy_srv.control.total_requests.load(Ordering::SeqCst),
            0,
            "proxy server must receive 0 requests when ProxyKind::None is set"
        );
        assert_eq!(
            proxy_srv.control.proxy_requests.load(Ordering::SeqCst),
            0,
            "proxy server must record 0 proxy requests when ProxyKind::None is set"
        );
        assert!(
            origin_srv.control.total_requests.load(Ordering::SeqCst) > 0,
            "origin server must receive direct requests when ProxyKind::None is set"
        );
    }

    #[test]
    fn large_file_over_4gib_segment_chunk_clamping_and_planning_is_32bit_safe() {
        let total_size: u64 = 5_000_000_000; // > u32::MAX (4 GiB)
        let id1 = "large-iso".to_string();
        let plan = crate::planner::plan_initial_segments(&id1, total_size, 1);
        assert_eq!(plan.len(), 1);
        assert_eq!(plan[0].start, 0);
        assert_eq!(plan[0].end, total_size - 1);

        // Must never truncate (current_end - cursor + 1) via `as usize` on 32-bit x86.
        assert_eq!(clamp_chunk_to_segment(65_536, 0, total_size - 1), 65_536);
        assert_eq!(
            clamp_chunk_to_segment(65_536, total_size - 100, total_size - 1),
            100
        );
        assert_eq!(clamp_chunk_to_segment(65_536, total_size, total_size - 1), 0);

        let id8 = "large-iso-8".to_string();
        let multi = crate::planner::plan_initial_segments(&id8, total_size, 8);
        assert_eq!(multi.len(), 8);
        assert_eq!(multi.first().unwrap().start, 0);
        assert_eq!(multi.last().unwrap().end, total_size - 1);
        let covered: u64 = multi.iter().map(|s| s.total_len()).sum();
        assert_eq!(covered, total_size);
    }
}
