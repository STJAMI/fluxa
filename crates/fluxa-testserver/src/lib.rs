//! Deterministic flaky HTTP/media/site test server harness for Fluxa.
//! Blueprint §15 & §16: "Every engine change needs a test using the local flaky-server harness."

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use http::{HeaderValue, Method, Request, Response, StatusCode};
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Full};
use hyper::body::{Frame, Incoming};
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use sha2::{Digest, Sha256};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

type RespBody = BoxBody<Bytes, Infallible>;

fn full_body(bytes: impl Into<Bytes>) -> RespBody {
    Full::new(bytes.into()).boxed()
}

pub const DEFAULT_TEST_FILE_SIZE: u64 = 52_428_800; // 50 MiB

struct ChannelBody(tokio::sync::mpsc::Receiver<Bytes>);

impl hyper::body::Body for ChannelBody {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        match self.0.poll_recv(cx) {
            std::task::Poll::Ready(Some(bytes)) => std::task::Poll::Ready(Some(Ok(Frame::data(bytes)))),
            std::task::Poll::Ready(None) => std::task::Poll::Ready(None),
            std::task::Poll::Pending => std::task::Poll::Pending,
        }
    }
}

fn make_streaming_body(
    start: u64,
    len: usize,
    ctrl: Arc<HarnessControl>,
) -> RespBody {
    let throttle_bps = ctrl.throttle_bps.load(Ordering::SeqCst);
    let per_conn_bps = ctrl.per_connection_throttle_bps.load(Ordering::SeqCst);
    if throttle_bps == 0 && per_conn_bps == 0 && len <= 1024 * 1024 {
        return full_body(generate_deterministic_range(start, len));
    }
    let (tx, rx) = tokio::sync::mpsc::channel::<Bytes>(4);
    tokio::spawn(async move {
        let effective_bps = if per_conn_bps > 0 {
            per_conn_bps
        } else {
            throttle_bps
        };
        let chunk_size = if effective_bps > 0 {
            ((effective_bps / 20) as usize).clamp(1024, 65536)
        } else {
            65536
        };
        let stream_start = std::time::Instant::now();
        let mut sent = 0usize;
        while sent < len {
            let this_chunk = (len - sent).min(chunk_size);
            let data = generate_deterministic_range(start + sent as u64, this_chunk);
            if tx.send(Bytes::from(data)).await.is_err() {
                break;
            }
            sent += this_chunk;
            if per_conn_bps > 0 {
                let target_elapsed = Duration::from_secs_f64(sent as f64 / per_conn_bps as f64);
                let elapsed = stream_start.elapsed();
                if target_elapsed > elapsed {
                    tokio::time::sleep(target_elapsed - elapsed).await;
                }
            }
            ctrl.acquire_throttle(this_chunk).await;
        }
    });
    ChannelBody(rx).boxed()
}

fn make_chunked_body(
    len: usize,
    ctrl: Arc<HarnessControl>,
) -> RespBody {
    let throttle_bps = ctrl.throttle_bps.load(Ordering::SeqCst);
    let (tx, rx) = tokio::sync::mpsc::channel::<Bytes>(4);
    tokio::spawn(async move {
        let chunk_size = if throttle_bps > 0 {
            ((throttle_bps / 20) as usize).clamp(512, 65536)
        } else {
            512
        };
        let mut sent = 0usize;
        while sent < len {
            let this_chunk = (len - sent).min(chunk_size);
            let data = generate_deterministic_range(sent as u64, this_chunk);
            if tx.send(Bytes::from(data)).await.is_err() {
                break;
            }
            sent += this_chunk;
            ctrl.acquire_throttle(this_chunk).await;
        }
    });
    ChannelBody(rx).boxed()
}

/// Deterministic byte value at offset `offset` so arbitrary-size files (up to multi-GB)
/// can be synthesized without allocating full buffers in memory.
#[inline]
pub fn deterministic_byte(offset: u64) -> u8 {
    ((offset.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407)) >> 56) as u8
}

/// Generates a deterministic slice for `[start..start+len)`.
pub fn generate_deterministic_range(start: u64, len: usize) -> Vec<u8> {
    let mut buf = vec![0u8; len];
    for (i, b) in buf.iter_mut().enumerate() {
        *b = deterministic_byte(start + i as u64);
    }
    buf
}

/// Computes the expected SHA-256 hex digest of a deterministic stream of length `total_size`.
pub fn expected_sha256_for_size(total_size: u64) -> String {
    let mut hasher = Sha256::new();
    let chunk_size = 64 * 1024usize;
    let mut offset = 0u64;
    while offset < total_size {
        let len = ((total_size - offset) as usize).min(chunk_size);
        let chunk = generate_deterministic_range(offset, len);
        hasher.update(&chunk);
        offset += len as u64;
    }
    hex::encode(hasher.finalize())
}

#[derive(Default)]
pub struct HarnessControl {
    pub total_requests: AtomicUsize,
    pub range_requests: AtomicUsize,
    pub proxy_requests: AtomicUsize,
    pub proxy_targets: std::sync::Mutex<Vec<String>>,
    pub proxy_auth_headers: std::sync::Mutex<Vec<String>>,
    pub recorded_requests: std::sync::Mutex<Vec<(String, std::collections::BTreeMap<String, String>)>>,
    pub drop_first_n_ranges: AtomicUsize,
    pub truncate_first_n_ranges: AtomicUsize,
    pub transient_503_count: AtomicUsize,
    pub slow_worker_once_delay_ms: AtomicU64,
    pub etag_version: AtomicU32,
    pub link_expired: AtomicBool,
    pub expire_after_n_ranges: AtomicUsize,
    pub throttle_chunk_delay_ms: AtomicU64,
    pub throttle_bps: AtomicU64,
    pub per_connection_throttle_bps: AtomicU64,
    pub throttle_lock: parking_lot::Mutex<Option<(std::time::Instant, f64)>>,
}

impl HarnessControl {
    pub async fn acquire_throttle(&self, bytes: usize) {
        let bps = self.throttle_bps.load(Ordering::SeqCst);
        if bps == 0 {
            return;
        }
        loop {
            let sleep_dur = {
                let mut guard = self.throttle_lock.lock();
                let now = std::time::Instant::now();
                let (last_time, tokens) = guard.get_or_insert_with(|| (now, bps as f64 * 0.1));
                let elapsed = now.duration_since(*last_time).as_secs_f64();
                *last_time = now;
                *tokens = (*tokens + elapsed * bps as f64).min(bps as f64 * 0.25);
                if *tokens >= bytes as f64 {
                    *tokens -= bytes as f64;
                    break;
                }
                let needed = bytes as f64 - *tokens;
                Duration::from_secs_f64(needed / bps as f64)
            };
            tokio::time::sleep(sleep_dur).await;
        }
    }
}

pub struct TestServerHandle {
    pub addr: SocketAddr,
    pub control: Arc<HarnessControl>,
    shutdown_tx: Option<oneshot::Sender<()>>,
}

impl TestServerHandle {
    pub async fn start() -> Self {
        Self::start_on(0).await
    }

    pub async fn start_on(port: u16) -> Self {
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        let listener = TcpListener::bind(addr)
            .await
            .unwrap_or_else(|e| panic!("bind local test server to {addr}: {e}"));
        let actual_addr = listener.local_addr().expect("local addr");
        let control = Arc::new(HarnessControl::default());
        control.etag_version.store(1, Ordering::SeqCst);

        let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();
        let ctrl_clone = Arc::clone(&control);

        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut shutdown_rx => break,
                    accept_res = listener.accept() => {
                        let Ok((stream, _)) = accept_res else { break; };
                        let io = TokioIo::new(stream);
                        let ctrl = Arc::clone(&ctrl_clone);
                        tokio::spawn(async move {
                            let svc = service_fn(move |req| {
                                handle_request(req, Arc::clone(&ctrl), actual_addr)
                            });
                            let _ = hyper::server::conn::http1::Builder::new()
                                .keep_alive(true)
                                .serve_connection(io, svc)
                                .await;
                        });
                    }
                }
            }
        });

        Self {
            addr: actual_addr,
            control,
            shutdown_tx: Some(shutdown_tx),
        }
    }

    pub fn url(&self, path: &str) -> String {
        if path.starts_with('/') {
            format!("http://{}{}", self.addr, path)
        } else {
            format!("http://{}/{}", self.addr, path)
        }
    }
}

impl Drop for TestServerHandle {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
}

fn parse_range_header(header_val: &str, total_size: u64) -> Option<(u64, u64)> {
    let rest = header_val.strip_prefix("bytes=")?;
    let (start_s, end_s) = rest.split_once('-')?;
    let start: u64 = start_s.trim().parse().ok()?;
    let end: u64 = if end_s.trim().is_empty() {
        total_size.saturating_sub(1)
    } else {
        end_s.trim().parse().ok()?
    };
    if start > end || start >= total_size {
        return None;
    }
    Some((start, end.min(total_size - 1)))
}

async fn handle_request(
    req: Request<Incoming>,
    ctrl: Arc<HarnessControl>,
    addr: SocketAddr,
) -> Result<Response<RespBody>, Infallible> {
    ctrl.total_requests.fetch_add(1, Ordering::SeqCst);
    let host_hdr = req
        .headers()
        .get("host")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if req.uri().authority().is_some() || (!host_hdr.is_empty() && host_hdr != addr.to_string()) {
        ctrl.proxy_requests.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut guard) = ctrl.proxy_targets.lock() {
            guard.push(req.uri().to_string());
        }
        if let Some(pa) = req
            .headers()
            .get("proxy-authorization")
            .and_then(|v| v.to_str().ok())
        {
            if let Ok(mut guard) = ctrl.proxy_auth_headers.lock() {
                guard.push(pa.to_string());
            }
        }
    }
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let query = req.uri().query().unwrap_or("").to_string();

    if let Ok(mut guard) = ctrl.recorded_requests.lock() {
        let mut hdrs = std::collections::BTreeMap::new();
        for (k, v) in req.headers() {
            if let Ok(val) = v.to_str() {
                hdrs.insert(k.as_str().to_ascii_lowercase(), val.to_string());
            }
        }
        guard.push((path.clone(), hdrs));
    }

    // Global transient 503 injection
    loop {
        let cur = ctrl.transient_503_count.load(Ordering::SeqCst);
        if cur == 0 {
            break;
        }
        if ctrl
            .transient_503_count
            .compare_exchange(cur, cur - 1, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            return Ok(Response::builder()
                .status(StatusCode::SERVICE_UNAVAILABLE)
                .body(full_body(&b"Simulated 503"[..]))
                .unwrap());
        }
    }

    let segments: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    match segments.as_slice() {
        ["range"] => {
            serve_range_endpoint(&req, &method, DEFAULT_TEST_FILE_SIZE, &ctrl, false).await
        }
        ["range", size_s] => {
            let size: u64 = size_s.parse().unwrap_or(DEFAULT_TEST_FILE_SIZE);
            serve_range_endpoint(&req, &method, size, &ctrl, false).await
        }
        ["flaky"] => {
            serve_range_endpoint(&req, &method, DEFAULT_TEST_FILE_SIZE, &ctrl, true).await
        }
        ["flaky", size_s] => {
            let size: u64 = size_s.parse().unwrap_or(DEFAULT_TEST_FILE_SIZE);
            serve_range_endpoint(&req, &method, size, &ctrl, true).await
        }
        ["norange"] => {
            serve_norange_endpoint(&method, DEFAULT_TEST_FILE_SIZE, &ctrl)
        }
        ["norange", size_s] => {
            let size: u64 = size_s.parse().unwrap_or(DEFAULT_TEST_FILE_SIZE);
            serve_norange_endpoint(&method, size, &ctrl)
        }
        ["chunked"] => {
            serve_chunked_endpoint(&method, DEFAULT_TEST_FILE_SIZE, &ctrl)
        }
        ["chunked", size_s] => {
            let size: u64 = size_s.parse().unwrap_or(DEFAULT_TEST_FILE_SIZE);
            serve_chunked_endpoint(&method, size, &ctrl)
        }
        ["reset"] => {
            ctrl.drop_first_n_ranges.store(2, Ordering::SeqCst);
            ctrl.truncate_first_n_ranges.store(2, Ordering::SeqCst);
            ctrl.expire_after_n_ranges.store(3, Ordering::SeqCst);
            ctrl.link_expired.store(false, Ordering::SeqCst);
            ctrl.transient_503_count.store(0, Ordering::SeqCst);
            Ok(Response::builder()
                .status(StatusCode::OK)
                .header("Content-Type", "text/plain")
                .body(full_body(&b"Test server harness state reset.\n"[..]))
                .unwrap())
        }
        ["redirect", hops_s, size_s] => {
            let hops: u32 = hops_s.parse().unwrap_or(0);
            let size: u64 = size_s.parse().unwrap_or(1024);
            if hops > 0 {
                let next = format!("http://{}/redirect/{}/{}", addr, hops - 1, size);
                Ok(Response::builder()
                    .status(StatusCode::FOUND)
                    .header("Location", next)
                    .body(full_body(Bytes::new()))
                    .unwrap())
            } else {
                let mut resp = serve_range_endpoint(&req, &method, size, &ctrl, false)
                    .await
                    .unwrap();
                resp.headers_mut().insert(
                    "Content-Disposition",
                    HeaderValue::from_static(
                        "attachment; filename*=UTF-8''final%20redirected%20file.bin",
                    ),
                );
                Ok(resp)
            }
        }
        ["mutable-etag", size_s] => {
            let size: u64 = size_s.parse().unwrap_or(1024);
            let ver = ctrl.etag_version.load(Ordering::SeqCst);
            let current_etag = format!("\"etag-v{ver}-{size}\"");
            if let Some(if_range) = req.headers().get("if-range").and_then(|v| v.to_str().ok()) {
                if if_range != current_etag {
                    return Ok(Response::builder()
                        .status(StatusCode::PRECONDITION_FAILED)
                        .header("ETag", current_etag)
                        .body(full_body(&b"ETag changed"[..]))
                        .unwrap());
                }
            }
            let mut resp = serve_range_endpoint(&req, &method, size, &ctrl, false)
                .await
                .unwrap();
            resp.headers_mut()
                .insert("ETag", HeaderValue::from_str(&current_etag).unwrap());
            Ok(resp)
        }
        ["expiring"] | ["expiring", _] => {
            let size: u64 = if segments.len() > 1 {
                segments[1].parse().unwrap_or(DEFAULT_TEST_FILE_SIZE)
            } else {
                DEFAULT_TEST_FILE_SIZE
            };
            let cookie_ok = req
                .headers()
                .get("cookie")
                .and_then(|v| v.to_str().ok())
                .map(|c| c.contains("session=valid"))
                .unwrap_or(false);
            let token_ok = query.contains("token=fresh");
            if !cookie_ok && !token_ok {
                if ctrl.link_expired.load(Ordering::SeqCst) {
                    return Ok(Response::builder()
                        .status(StatusCode::FORBIDDEN)
                        .body(full_body(&b"Link expired"[..]))
                        .unwrap());
                }
                if method != Method::HEAD && req.headers().contains_key("range") {
                    loop {
                        let rem = ctrl.expire_after_n_ranges.load(Ordering::SeqCst);
                        if rem == 0 {
                            break;
                        }
                        if ctrl
                            .expire_after_n_ranges
                            .compare_exchange(rem, rem - 1, Ordering::SeqCst, Ordering::SeqCst)
                            .is_ok()
                        {
                            if rem == 1 {
                                ctrl.link_expired.store(true, Ordering::SeqCst);
                            }
                            break;
                        }
                    }
                }
            }
            serve_range_endpoint(&req, &method, size, &ctrl, false).await
        }
        ["auth-basic", size_s] => {
            let size: u64 = size_s.parse().unwrap_or(1024);
            let expected = format!(
                "Basic {}",
                base64::Engine::encode(&base64::engine::general_purpose::STANDARD, "fluxa:secret")
            );
            let auth_ok = req
                .headers()
                .get("authorization")
                .and_then(|v| v.to_str().ok())
                .map(|a| a.trim() == expected)
                .unwrap_or(false);
            if !auth_ok {
                return Ok(Response::builder()
                    .status(StatusCode::UNAUTHORIZED)
                    .header("WWW-Authenticate", "Basic realm=\"FluxaTest\"")
                    .body(full_body(&b"Unauthorized"[..]))
                    .unwrap());
            }
            serve_range_endpoint(&req, &method, size, &ctrl, false).await
        }
        ["robots.txt"] => Ok(Response::builder()
            .status(StatusCode::OK)
            .header("Content-Type", "text/plain")
            .body(full_body(&b"User-agent: *\nDisallow: /site/private/\n"[..]))
            .unwrap()),
        ["site", "index.html"] => {
            let html = format!(
                r#"<!doctype html><html><body>
                <a href="http://{addr}/range/4096">Archive.zip</a>
                <a href="/site/page2.html">Page 2</a>
                <a href="/site/private/secret.zip">Secret</a>
                <img src="/site/photo.jpg" />
                </body></html>"#
            );
            Ok(Response::builder()
                .status(StatusCode::OK)
                .header("Content-Type", "text/html")
                .body(full_body(html))
                .unwrap())
        }
        ["site", "page2.html"] => {
            let html = r#"<!doctype html><html><body>
                <a href="/site/manual.pdf">Manual PDF</a>
                <a href="/site/clip.mp4">Video Clip</a>
            </body></html>"#;
            Ok(Response::builder()
                .status(StatusCode::OK)
                .header("Content-Type", "text/html")
                .body(full_body(html.as_bytes()))
                .unwrap())
        }
        ["site", "photo.jpg"]
        | ["site", "manual.pdf"]
        | ["site", "clip.mp4"]
        | ["site", "private", "secret.zip"] => {
            serve_range_endpoint(&req, &method, 2048, &ctrl, false).await
        }
        ["hls", "master.m3u8"] => {
            let m3u8 = "#EXTM3U\n\
                #EXT-X-STREAM-INF:BANDWIDTH=1500000,RESOLUTION=1280x720,NAME=\"720p\"\n\
                variant_720p.m3u8\n\
                #EXT-X-STREAM-INF:BANDWIDTH=4000000,RESOLUTION=1920x1080,NAME=\"1080p\"\n\
                variant_1080p.m3u8\n";
            Ok(Response::builder()
                .status(StatusCode::OK)
                .header("Content-Type", "application/vnd.apple.mpegurl")
                .body(full_body(m3u8.as_bytes()))
                .unwrap())
        }
        ["hls", "variant_720p.m3u8"] | ["hls", "variant_1080p.m3u8"] => {
            let m3u8 = "#EXTM3U\n\
                #EXT-X-VERSION:3\n\
                #EXT-X-TARGETDURATION:4\n\
                #EXTINF:4.0,\n\
                seg_0.ts\n\
                #EXTINF:4.0,\n\
                seg_1.ts\n\
                #EXTINF:4.0,\n\
                seg_2.ts\n\
                #EXT-X-ENDLIST\n";
            Ok(Response::builder()
                .status(StatusCode::OK)
                .header("Content-Type", "application/vnd.apple.mpegurl")
                .body(full_body(m3u8.as_bytes()))
                .unwrap())
        }
        ["hls", seg_name] if seg_name.starts_with("seg_") => {
            let idx: u64 = seg_name
                .trim_start_matches("seg_")
                .trim_end_matches(".ts")
                .parse()
                .unwrap_or(0);
            let data = generate_deterministic_range(idx * 1024, 1024);
            Ok(Response::builder()
                .status(StatusCode::OK)
                .header("Content-Type", "video/mp2t")
                .header("Content-Length", data.len().to_string())
                .body(full_body(data))
                .unwrap())
        }
        ["dash", "manifest.mpd"] => {
            let mpd = r#"<?xml version="1.0" encoding="UTF-8"?>
<MPD xmlns="urn:mpeg:dash:schema:mpd:2011" type="static" mediaPresentationDuration="PT12S" minBufferTime="PT2S">
  <Period>
    <AdaptationSet mimeType="video/mp4" contentType="video">
      <Representation id="video_1080p" bandwidth="4000000" width="1920" height="1080">
        <SegmentList timescale="1000" duration="4000">
          <Initialization sourceURL="init_video.mp4"/>
          <SegmentURL media="seg_video_0.m4s"/>
          <SegmentURL media="seg_video_1.m4s"/>
          <SegmentURL media="seg_video_2.m4s"/>
        </SegmentList>
      </Representation>
      <Representation id="video_720p" bandwidth="1800000" width="1280" height="720">
        <SegmentList timescale="1000" duration="4000">
          <Initialization sourceURL="init_video.mp4"/>
          <SegmentURL media="seg_video_0.m4s"/>
          <SegmentURL media="seg_video_1.m4s"/>
        </SegmentList>
      </Representation>
    </AdaptationSet>
  </Period>
</MPD>"#;
            Ok(Response::builder()
                .status(StatusCode::OK)
                .header("Content-Type", "application/dash+xml")
                .body(full_body(mpd.as_bytes()))
                .unwrap())
        }
        ["dash", seg_name] if seg_name.starts_with("init_") || seg_name.starts_with("seg_") => {
            let data = generate_deterministic_range(1024, 1024);
            Ok(Response::builder()
                .status(StatusCode::OK)
                .header("Content-Type", "video/mp4")
                .header("Content-Length", data.len().to_string())
                .body(full_body(data))
                .unwrap())
        }
        _ => Ok(Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(full_body(&b"Not Found"[..]))
            .unwrap()),
    }
}

fn serve_norange_endpoint(
    method: &Method,
    size: u64,
    ctrl: &Arc<HarnessControl>,
) -> Result<Response<RespBody>, Infallible> {
    let body = if method == Method::HEAD {
        full_body(Bytes::new())
    } else {
        make_streaming_body(0, size as usize, Arc::clone(ctrl))
    };
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header("Content-Length", size.to_string())
        .header("Accept-Ranges", "none")
        .header("Content-Type", "application/octet-stream")
        .header(
            "Content-Disposition",
            format!("attachment; filename=\"norange-{size}.bin\""),
        )
        .body(body)
        .unwrap())
}

fn serve_chunked_endpoint(
    method: &Method,
    size: u64,
    ctrl: &Arc<HarnessControl>,
) -> Result<Response<RespBody>, Infallible> {
    if method == Method::HEAD {
        // Streaming endpoints without known size refuse HEAD so prober falls back to GET
        return Ok(Response::builder()
            .status(StatusCode::METHOD_NOT_ALLOWED)
            .body(full_body(Bytes::new()))
            .unwrap());
    }
    let body = make_chunked_body(size as usize, Arc::clone(ctrl));
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header("Content-Type", "application/octet-stream")
        .header(
            "Content-Disposition",
            format!("attachment; filename=\"chunked-{size}.bin\""),
        )
        .body(body)
        .unwrap())
}

async fn serve_range_endpoint(
    req: &Request<Incoming>,
    method: &Method,
    total_size: u64,
    ctrl: &Arc<HarnessControl>,
    flaky: bool,
) -> Result<Response<RespBody>, Infallible> {
    let etag = format!("\"etag-v1-{total_size}\"");
    let last_mod = "Wed, 11 Nov 2026 12:00:00 GMT";
    let disp = format!("attachment; filename=\"test-{total_size}.bin\"");

    if *method == Method::HEAD {
        return Ok(Response::builder()
            .status(StatusCode::OK)
            .header("Content-Length", total_size.to_string())
            .header("Accept-Ranges", "bytes")
            .header("ETag", &etag)
            .header("Last-Modified", last_mod)
            .header("Content-Type", "application/octet-stream")
            .header("Content-Disposition", &disp)
            .body(full_body(Bytes::new()))
            .unwrap());
    }

    if let Some(range_hdr) = req.headers().get("range").and_then(|v| v.to_str().ok()) {
        ctrl.range_requests.fetch_add(1, Ordering::SeqCst);

        let delay = ctrl.slow_worker_once_delay_ms.swap(0, Ordering::SeqCst);
        if delay > 0 {
            tokio::time::sleep(Duration::from_millis(delay)).await;
        }

        if flaky {
            loop {
                let drops = ctrl.drop_first_n_ranges.load(Ordering::SeqCst);
                if drops == 0 {
                    break;
                }
                if ctrl
                    .drop_first_n_ranges
                    .compare_exchange(drops, drops - 1, Ordering::SeqCst, Ordering::SeqCst)
                    .is_ok()
                {
                    return Ok(Response::builder()
                        .status(StatusCode::INTERNAL_SERVER_ERROR)
                        .body(full_body(&b"Simulated dropped range"[..]))
                        .unwrap());
                }
            }
        }

        if let Some((start, end)) = parse_range_header(range_hdr, total_size) {
            let len = (end - start + 1) as usize;
            let chunk_delay = ctrl.throttle_chunk_delay_ms.load(Ordering::SeqCst);
            if chunk_delay > 0 {
                tokio::time::sleep(Duration::from_millis(chunk_delay)).await;
            }

            // Simulate mid-stream socket truncation on first N range requests if configured
            if flaky {
                loop {
                    let truncs = ctrl.truncate_first_n_ranges.load(Ordering::SeqCst);
                    if truncs == 0 {
                        break;
                    }
                    if ctrl
                        .truncate_first_n_ranges
                        .compare_exchange(truncs, truncs - 1, Ordering::SeqCst, Ordering::SeqCst)
                        .is_ok()
                    {
                        let half_len = (len / 2).max(1);
                        let partial = make_streaming_body(start, half_len, Arc::clone(ctrl));
                        return Ok(Response::builder()
                            .status(StatusCode::PARTIAL_CONTENT)
                            .header("Accept-Ranges", "bytes")
                            .header(
                                "Content-Range",
                                format!("bytes {start}-{end}/{total_size}"),
                            )
                            .header("ETag", &etag)
                            .header("Last-Modified", last_mod)
                            .header("Content-Type", "application/octet-stream")
                            .body(partial)
                            .unwrap());
                    }
                }
            }

            let body = make_streaming_body(start, len, Arc::clone(ctrl));
            return Ok(Response::builder()
                .status(StatusCode::PARTIAL_CONTENT)
                .header("Content-Length", len.to_string())
                .header("Accept-Ranges", "bytes")
                .header(
                    "Content-Range",
                    format!("bytes {start}-{end}/{total_size}"),
                )
                .header("ETag", &etag)
                .header("Last-Modified", last_mod)
                .header("Content-Type", "application/octet-stream")
                .header("Content-Disposition", &disp)
                .body(body)
                .unwrap());
        } else {
            return Ok(Response::builder()
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header("Content-Range", format!("bytes */{total_size}"))
                .body(full_body(Bytes::new()))
                .unwrap());
        }
    }

    let body = make_streaming_body(0, total_size as usize, Arc::clone(ctrl));
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header("Content-Length", total_size.to_string())
        .header("Accept-Ranges", "bytes")
        .header("ETag", &etag)
        .header("Last-Modified", last_mod)
        .header("Content-Type", "application/octet-stream")
        .header("Content-Disposition", &disp)
        .body(body)
        .unwrap())
}

/// Lightweight deterministic mock FTP server for testing FTP downloads, SIZE commands, and REST resume.
pub struct MockFtpServer {
    pub addr: SocketAddr,
    shutdown_tx: Option<oneshot::Sender<()>>,
}

impl MockFtpServer {
    pub async fn spawn(file_bytes: Vec<u8>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (shutdown_tx, mut shutdown_rx) = oneshot::channel();
        let file_data = Arc::new(file_bytes);

        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut shutdown_rx => break,
                    accept_res = listener.accept() => {
                        let Ok((stream, _)) = accept_res else { break };
                        let data = Arc::clone(&file_data);
                        tokio::spawn(async move {
                            handle_mock_ftp_client(stream, data).await;
                        });
                    }
                }
            }
        });

        Self {
            addr,
            shutdown_tx: Some(shutdown_tx),
        }
    }

    pub async fn spawn_with_multiline_banners(file_bytes: Vec<u8>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (shutdown_tx, mut shutdown_rx) = oneshot::channel();
        let file_data = Arc::new(file_bytes);

        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut shutdown_rx => break,
                    accept_res = listener.accept() => {
                        let Ok((stream, _)) = accept_res else { break };
                        let data = Arc::clone(&file_data);
                        tokio::spawn(async move {
                            handle_mock_ftp_client_multiline(stream, data).await;
                        });
                    }
                }
            }
        });

        Self {
            addr,
            shutdown_tx: Some(shutdown_tx),
        }
    }

    pub fn url(&self, path: &str) -> String {
        let clean_path = if path.starts_with('/') { path } else { &format!("/{path}") };
        format!("ftp://127.0.0.1:{}{}", self.addr.port(), clean_path)
    }
}

impl Drop for MockFtpServer {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
}

async fn handle_mock_ftp_client(stream: tokio::net::TcpStream, file_data: Arc<Vec<u8>>) {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);

    if write_half.write_all(b"220 Fluxa Mock FTP Service ready\r\n").await.is_err() {
        return;
    }
    let _ = write_half.flush().await;

    let mut rest_offset = 0u64;
    let mut pasv_listener: Option<TcpListener> = None;

    let mut line = String::new();
    while let Ok(n) = reader.read_line(&mut line).await {
        if n == 0 {
            break;
        }
        let trimmed = line.trim().to_string();
        line.clear();
        let parts: Vec<&str> = trimmed.splitn(2, ' ').collect();
        let cmd = parts[0].to_ascii_uppercase();
        let arg = if parts.len() > 1 { parts[1] } else { "" };

        match cmd.as_str() {
            "USER" => {
                let _ = write_half.write_all(b"331 Password required\r\n").await;
                let _ = write_half.flush().await;
            }
            "PASS" => {
                let _ = write_half.write_all(b"230 User logged in, proceed\r\n").await;
                let _ = write_half.flush().await;
            }
            "TYPE" => {
                let _ = write_half.write_all(b"200 Type set to I\r\n").await;
                let _ = write_half.flush().await;
            }
            "SIZE" => {
                let resp = format!("213 {}\r\n", file_data.len());
                let _ = write_half.write_all(resp.as_bytes()).await;
                let _ = write_half.flush().await;
            }
            "PASV" => {
                match TcpListener::bind("127.0.0.1:0").await {
                    Ok(pl) => {
                        let p = pl.local_addr().unwrap().port();
                        let p1 = p / 256;
                        let p2 = p % 256;
                        let resp = format!("227 Entering Passive Mode (127,0,0,1,{},{})\r\n", p1, p2);
                        pasv_listener = Some(pl);
                        let _ = write_half.write_all(resp.as_bytes()).await;
                        let _ = write_half.flush().await;
                    }
                    Err(_) => {
                        let _ = write_half.write_all(b"425 Cannot open data connection\r\n").await;
                        let _ = write_half.flush().await;
                    }
                }
            }
            "REST" => {
                if let Ok(off) = arg.parse::<u64>() {
                    rest_offset = off;
                    let resp = format!("350 Restarting at {}\r\n", off);
                    let _ = write_half.write_all(resp.as_bytes()).await;
                    let _ = write_half.flush().await;
                } else {
                    let _ = write_half.write_all(b"501 Syntax error in parameters\r\n").await;
                    let _ = write_half.flush().await;
                }
            }
            "RETR" => {
                let Some(listener) = pasv_listener.take() else {
                    let _ = write_half.write_all(b"425 Use PASV first\r\n").await;
                    let _ = write_half.flush().await;
                    continue;
                };

                let _ = write_half.write_all(b"150 Opening BINARY mode data connection\r\n").await;
                let _ = write_half.flush().await;

                let data_slice = if (rest_offset as usize) < file_data.len() {
                    file_data[rest_offset as usize..].to_vec()
                } else {
                    Vec::new()
                };

                match tokio::time::timeout(Duration::from_secs(5), listener.accept()).await {
                    Ok(Ok((mut data_socket, _))) => {
                        let _ = data_socket.write_all(&data_slice).await;
                        let _ = data_socket.flush().await;
                        let _ = data_socket.shutdown().await;
                        let _ = write_half.write_all(b"226 Transfer complete\r\n").await;
                        let _ = write_half.flush().await;
                    }
                    _ => {
                        let _ = write_half.write_all(b"426 Connection closed; transfer aborted\r\n").await;
                        let _ = write_half.flush().await;
                    }
                }
                rest_offset = 0;
            }
            "QUIT" => {
                let _ = write_half.write_all(b"221 Goodbye\r\n").await;
                let _ = write_half.flush().await;
                break;
            }
            _ => {
                let _ = write_half.write_all(b"502 Command not implemented\r\n").await;
                let _ = write_half.flush().await;
            }
        }
    }
}

async fn handle_mock_ftp_client_multiline(stream: tokio::net::TcpStream, file_data: Arc<Vec<u8>>) {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);

    // Multiline greeting banner
    let greeting = b"220-Welcome to Fluxa RFC 959 Server\r\n220-Notice: All transfers logged\r\n220 Ready for commands\r\n";
    if write_half.write_all(greeting).await.is_err() {
        return;
    }
    let _ = write_half.flush().await;

    let mut rest_offset = 0u64;
    let mut pasv_listener: Option<TcpListener> = None;

    let mut line = String::new();
    while let Ok(n) = reader.read_line(&mut line).await {
        if n == 0 {
            break;
        }
        let trimmed = line.trim().to_string();
        line.clear();
        let parts: Vec<&str> = trimmed.splitn(2, ' ').collect();
        let cmd = parts[0].to_ascii_uppercase();
        let arg = if parts.len() > 1 { parts[1] } else { "" };

        match cmd.as_str() {
            "USER" => {
                let _ = write_half.write_all(b"331 Password required\r\n").await;
                let _ = write_half.flush().await;
            }
            "PASS" => {
                let pass_reply = b"230-User logged in successfully\r\n230-Disk quota: unlimited\r\n230 Authorized\r\n";
                let _ = write_half.write_all(pass_reply).await;
                let _ = write_half.flush().await;
            }
            "TYPE" => {
                let _ = write_half.write_all(b"200 Type set to I\r\n").await;
                let _ = write_half.flush().await;
            }
            "SIZE" => {
                let resp = format!("213 {}\r\n", file_data.len());
                let _ = write_half.write_all(resp.as_bytes()).await;
                let _ = write_half.flush().await;
            }
            "PASV" => {
                match TcpListener::bind("127.0.0.1:0").await {
                    Ok(pl) => {
                        let p = pl.local_addr().unwrap().port();
                        let p1 = p / 256;
                        let p2 = p % 256;
                        let resp = format!("227 Entering Passive Mode (127,0,0,1,{},{}).\r\n", p1, p2);
                        pasv_listener = Some(pl);
                        let _ = write_half.write_all(resp.as_bytes()).await;
                        let _ = write_half.flush().await;
                    }
                    Err(_) => {
                        let _ = write_half.write_all(b"425 Cannot open data connection\r\n").await;
                        let _ = write_half.flush().await;
                    }
                }
            }
            "REST" => {
                if let Ok(off) = arg.parse::<u64>() {
                    rest_offset = off;
                    let resp = format!("350 Restarting at {}\r\n", off);
                    let _ = write_half.write_all(resp.as_bytes()).await;
                    let _ = write_half.flush().await;
                } else {
                    let _ = write_half.write_all(b"501 Syntax error in parameters\r\n").await;
                    let _ = write_half.flush().await;
                }
            }
            "RETR" => {
                let pl = pasv_listener.take();
                if let Some(listener) = pl {
                    let _ = write_half.write_all(b"150 Opening BINARY mode data connection\r\n").await;
                    let _ = write_half.flush().await;

                    let data_slice = if (rest_offset as usize) < file_data.len() {
                        file_data[rest_offset as usize..].to_vec()
                    } else {
                        Vec::new()
                    };

                    match tokio::time::timeout(Duration::from_secs(5), listener.accept()).await {
                        Ok(Ok((mut data_socket, _))) => {
                            let _ = data_socket.write_all(&data_slice).await;
                            let _ = data_socket.flush().await;
                            let _ = data_socket.shutdown().await;
                            let _ = write_half.write_all(b"226 Transfer complete\r\n").await;
                            let _ = write_half.flush().await;
                        }
                        _ => {
                            let _ = write_half.write_all(b"426 Connection closed; transfer aborted\r\n").await;
                            let _ = write_half.flush().await;
                        }
                    }
                    rest_offset = 0;
                } else {
                    let _ = write_half.write_all(b"425 Use PASV first\r\n").await;
                    let _ = write_half.flush().await;
                }
            }
            "QUIT" => {
                let _ = write_half.write_all(b"221 Goodbye\r\n").await;
                let _ = write_half.flush().await;
                break;
            }
            _ => {
                let _ = write_half.write_all(b"502 Command not implemented\r\n").await;
                let _ = write_half.flush().await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn harness_serves_deterministic_ranges() {
        let server = TestServerHandle::start().await;
        let full = generate_deterministic_range(0, 1024);
        let part_a = generate_deterministic_range(0, 512);
        let part_b = generate_deterministic_range(512, 512);
        assert_eq!(&full[..512], part_a.as_slice());
        assert_eq!(&full[512..], part_b.as_slice());
        assert!(server.url("/range/1024").starts_with("http://127.0.0.1:"));
    }

    #[tokio::test]
    async fn harness_serves_all_required_ui_test_endpoints() {
        let server = TestServerHandle::start().await;
        let client = reqwest::Client::new();

        // 1. /range and /range/<bytes>
        let res = client.head(server.url("/range")).send().await.unwrap();
        assert_eq!(res.status(), reqwest::StatusCode::OK);
        assert_eq!(
            res.headers()
                .get("content-length")
                .unwrap()
                .to_str()
                .unwrap(),
            DEFAULT_TEST_FILE_SIZE.to_string()
        );

        let res = client
            .get(server.url("/range/2048"))
            .header("range", "bytes=0-1023")
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), reqwest::StatusCode::PARTIAL_CONTENT);
        let bytes = res.bytes().await.unwrap();
        assert_eq!(bytes.len(), 1024);
        assert_eq!(&bytes[..], &generate_deterministic_range(0, 1024)[..]);

        // 2. /norange
        let res = client.get(server.url("/norange/512")).send().await.unwrap();
        assert_eq!(res.status(), reqwest::StatusCode::OK);
        assert_eq!(
            res.headers().get("accept-ranges").unwrap().to_str().unwrap(),
            "none"
        );
        let bytes = res.bytes().await.unwrap();
        assert_eq!(bytes.len(), 512);

        // 3. /chunked
        let res = client.get(server.url("/chunked/512")).send().await.unwrap();
        assert_eq!(res.status(), reqwest::StatusCode::OK);
        assert!(res.headers().get("content-length").is_none());
        let bytes = res.bytes().await.unwrap();
        assert_eq!(bytes.len(), 512);

        // 4. /flaky (drops initial range)
        server.control.drop_first_n_ranges.store(1, Ordering::SeqCst);
        let res = client
            .get(server.url("/flaky/1024"))
            .header("range", "bytes=0-511")
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), reqwest::StatusCode::INTERNAL_SERVER_ERROR);
        // Second attempt succeeds
        let res = client
            .get(server.url("/flaky/1024"))
            .header("range", "bytes=0-511")
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), reqwest::StatusCode::PARTIAL_CONTENT);

        // 5. /expiring (expires after N ranges)
        server.control.expire_after_n_ranges.store(1, Ordering::SeqCst);
        let res = client
            .get(server.url("/expiring/1024"))
            .header("range", "bytes=0-511")
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), reqwest::StatusCode::PARTIAL_CONTENT);
        let res = client
            .get(server.url("/expiring/1024"))
            .header("range", "bytes=512-1023")
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), reqwest::StatusCode::FORBIDDEN);

        // 6. Throttling
        server.control.throttle_bps.store(100_000, Ordering::SeqCst);
        let t0 = std::time::Instant::now();
        let res = client.get(server.url("/range/30000")).send().await.unwrap();
        let bytes = res.bytes().await.unwrap();
        assert_eq!(bytes.len(), 30000);
        let elapsed = t0.elapsed();
        // 30,000 bytes at 100,000 bytes/s should take at least ~200ms
        assert!(elapsed >= Duration::from_millis(150), "Elapsed: {:?}", elapsed);
    }
}
