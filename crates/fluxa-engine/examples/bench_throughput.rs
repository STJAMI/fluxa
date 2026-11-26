//! Reproducible local multi-segment throughput benchmark for Fluxa.
//!
//! Spawns a local `fluxa-testserver` with per-connection throttling (2 MiB/s per connection)
//! serving a deterministic 16 MiB payload, downloads it via:
//!   1. Single-stream baseline (1 connection)
//!   2. Fluxa segmented engine (8 connections)
//!
//! Verifies identical SHA-256 on both and prints a Markdown results table.

use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::time::Instant;

use fluxa_common::{ChecksumAlgo, ProxyConfig, StreamMode};
use fluxa_engine::{
    compute_file_checksum, run_http_download_job, EngineJobConfig, HierarchicalLimiter,
    JobControlHandle, TokenBucketLimiter,
};
use fluxa_testserver::{expected_sha256_for_size, TestServerHandle};

const PAYLOAD_BYTES: u64 = 16 * 1024 * 1024; // 16 MiB
const PER_CONN_THROTTLE_BPS: u64 = 2 * 1024 * 1024; // 2 MiB/s per connection

async fn run_case(
    id: &str,
    url: &str,
    file_name: &str,
    mode: StreamMode,
    max_connections: u8,
    dir: &std::path::Path,
) -> (f64, String) {
    let cfg = EngineJobConfig {
        id: id.to_string(),
        url: url.to_string(),
        mirrors: Vec::new(),
        output_dir: dir.to_path_buf(),
        file_name: file_name.to_string(),
        total_size: Some(PAYLOAD_BYTES),
        mode,
        max_connections,
        headers: BTreeMap::new(),
        cookies: None,
        referer: None,
        user_agent: None,
        auth: None,
        proxy: Some(ProxyConfig::none()),
        ignore_tls_errors: false,
        etag: None,
        last_modified: None,
        checksum_algo: None,
        expected_checksum: None,
        write_motw: false,
        max_segment_retries: 3,
        chunk_stall_timeout: None,
        temp_dir: None,
    };

    let global_limiter = TokenBucketLimiter::new(None);
    let limiter = HierarchicalLimiter::new(global_limiter, None);
    let control = JobControlHandle::new();

    let started = Instant::now();
    let _outcome = run_http_download_job(
        cfg.clone(),
        None,
        limiter,
        control,
        |_site, _dl, _speed, _segs| {},
        |_recs| {},
    )
    .await
    .expect("benchmark download failed");
    let elapsed_secs = started.elapsed().as_secs_f64();

    let digest = compute_file_checksum(&cfg.final_path(), ChecksumAlgo::Sha256)
        .expect("compute sha256 on benchmark output");
    (elapsed_secs, digest)
}

#[tokio::main]
async fn main() {
    let server = TestServerHandle::start().await;
    server
        .control
        .per_connection_throttle_bps
        .store(PER_CONN_THROTTLE_BPS, Ordering::SeqCst);

    let url = server.url(&format!("/range/{PAYLOAD_BYTES}"));
    let expected_sha256 = expected_sha256_for_size(PAYLOAD_BYTES);
    let tmp = tempfile::tempdir().expect("create temp benchmark dir");

    let (single_secs, single_sha) = run_case(
        "bench-single",
        &url,
        "payload_single.bin",
        StreamMode::Single,
        1,
        tmp.path(),
    )
    .await;

    let (seg_secs, seg_sha) = run_case(
        "bench-segmented",
        &url,
        "payload_segmented.bin",
        StreamMode::Segmented,
        8,
        tmp.path(),
    )
    .await;

    assert_eq!(
        single_sha, expected_sha256,
        "Single-stream SHA-256 mismatch!"
    );
    assert_eq!(seg_sha, expected_sha256, "Segmented SHA-256 mismatch!");
    assert_eq!(single_sha, seg_sha, "Single vs Segmented SHA-256 mismatch!");

    let size_mib = PAYLOAD_BYTES as f64 / (1024.0 * 1024.0);
    let single_mib_s = size_mib / single_secs;
    let seg_mib_s = size_mib / seg_secs;
    let speedup = single_secs / seg_secs;

    println!("### Fluxa Local Multi-Segment Throughput Benchmark");
    println!(
        "Payload: **{:.0} MiB** | Per-connection throttle: **{:.0} MiB/s** | Expected SHA-256: `{}`\n",
        size_mib,
        PER_CONN_THROTTLE_BPS as f64 / (1024.0 * 1024.0),
        expected_sha256
    );
    println!("| Mode | Connections | Elapsed (s) | Throughput (MiB/s) | Speedup | SHA-256 Match |");
    println!("|---|---:|---:|---:|---:|:---:|");
    println!(
        "| Single-stream baseline | 1 | {:.2} | {:.2} | 1.00x | PASS |",
        single_secs, single_mib_s
    );
    println!(
        "| Fluxa segmented engine | 8 | {:.2} | {:.2} | {:.2}x | PASS |",
        seg_secs, seg_mib_s, speedup
    );
}
