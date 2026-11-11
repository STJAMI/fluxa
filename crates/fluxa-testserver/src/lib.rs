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
    pub drop_first_n_ranges: AtomicUsize,
    pub truncate_first_n_ranges: AtomicUsize,
    pub transient_503_count: AtomicUsize,
    pub slow_worker_once_delay_ms: AtomicU64,
    pub etag_version: AtomicU32,
    pub link_expired: AtomicBool,
    pub expire_after_n_ranges: AtomicUsize,
    pub throttle_chunk_delay_ms: AtomicU64,
}

pub struct TestServerHandle {
    pub addr: SocketAddr,
    pub control: Arc<HarnessControl>,
    shutdown_tx: Option<oneshot::Sender<()>>,
}

impl TestServerHandle {
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind local test server");
        let addr = listener.local_addr().expect("local addr");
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
                                handle_request(req, Arc::clone(&ctrl), addr)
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
            addr,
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
        ["range", size_s] => {
            let size: u64 = size_s.parse().unwrap_or(1024);
            serve_range_endpoint(&req, &method, size, &ctrl, false).await
        }
        ["flaky", size_s] => {
            let size: u64 = size_s.parse().unwrap_or(1024);
            serve_range_endpoint(&req, &method, size, &ctrl, true).await
        }
        ["norange", size_s] => {
            let size: u64 = size_s.parse().unwrap_or(1024);
            let body = if method == Method::HEAD {
                Vec::new()
            } else {
                generate_deterministic_range(0, size as usize)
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
                .body(full_body(body))
                .unwrap())
        }
        ["chunked", size_s] => {
            let size: u64 = size_s.parse().unwrap_or(1024);
            if method == Method::HEAD {
                // Streaming endpoints without known size refuse HEAD so prober falls back to GET
                return Ok(Response::builder()
                    .status(StatusCode::METHOD_NOT_ALLOWED)
                    .body(full_body(Bytes::new()))
                    .unwrap());
            }
            let data = generate_deterministic_range(0, size as usize);
            let chunks: Vec<Bytes> = data
                .chunks(512)
                .map(Bytes::copy_from_slice)
                .collect();
            let stream_body = ChunkedDataBody(chunks.into_iter()).boxed();
            Ok(Response::builder()
                .status(StatusCode::OK)
                .header("Content-Type", "application/octet-stream")
                .body(stream_body)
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
        ["expiring", size_s] => {
            let size: u64 = size_s.parse().unwrap_or(1024);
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
        _ => Ok(Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(full_body(&b"Not Found"[..]))
            .unwrap()),
    }
}

struct ChunkedDataBody(std::vec::IntoIter<Bytes>);

impl hyper::body::Body for ChunkedDataBody {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        std::task::Poll::Ready(self.0.next().map(|b| Ok(Frame::data(b))))
    }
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
                        let partial = generate_deterministic_range(start, half_len);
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
                            .body(full_body(partial))
                            .unwrap());
                    }
                }
            }

            let body = generate_deterministic_range(start, len);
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
                .body(full_body(body))
                .unwrap());
        } else {
            return Ok(Response::builder()
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header("Content-Range", format!("bytes */{total_size}"))
                .body(full_body(Bytes::new()))
                .unwrap());
        }
    }

    let body = generate_deterministic_range(0, total_size as usize);
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header("Content-Length", total_size.to_string())
        .header("Accept-Ranges", "bytes")
        .header("ETag", &etag)
        .header("Last-Modified", last_mod)
        .header("Content-Type", "application/octet-stream")
        .header("Content-Disposition", &disp)
        .body(full_body(body))
        .unwrap())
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
}
