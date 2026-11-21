// Tests for queue Start/Stop cycle and auto-pumping prevention.
// Tests the fix for:
// 1. Queue Start does nothing after Stop:
//    Clicking Start on a queue activates the queue and transitions eligible
//    Paused/Queued downloads in that queue so up to max_parallel start immediately
//    and the rest stay Queued (in queue_position order).
//    Clicking Stop pauses active downloads, marks the queue stopped, and prevents
//    auto-pumping until Start is clicked again.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use fluxa_common::{
    AddDownloadRequest, ConflictPolicy, CoreCommand, DownloadStatus, ProxyConfig, QueueConfig,
    StartMode,
};
use fluxa_testserver::TestServerHandle;
use tempfile::TempDir;

use crate::db::StorageDb;
use crate::manager::CoreManager;

fn make_manager(tmp: &TempDir) -> Arc<CoreManager> {
    let db = Arc::new(StorageDb::open_in_memory().expect("in-memory db"));
    let mut settings = db.load_settings().expect("load settings");
    settings.proxy = ProxyConfig::none();
    settings.prevent_sleep_while_downloading = false;
    settings.toast_on_complete = false;
    settings.default_download_dir = tmp.path().to_string_lossy().to_string();
    db.save_settings(&settings).expect("save settings");
    CoreManager::new(db, tmp.path().to_path_buf(), false)
}

fn make_queued_req(url: &str, file_name: &str, dir: &TempDir) -> AddDownloadRequest {
    AddDownloadRequest {
        url: url.to_string(),
        mirrors: vec![],
        file_name: Some(file_name.to_string()),
        dir: Some(dir.path().to_string_lossy().to_string()),
        category_id: None,
        queue_id: None,
        max_connections: Some(2),
        speed_limit_bps: None,
        referer: None,
        user_agent: None,
        headers: BTreeMap::new(),
        cookies: None,
        auth: None,
        proxy: Some(ProxyConfig::none()),
        ignore_tls_errors: Some(false),
        checksum_algo: None,
        expected_checksum: None,
        conflict_policy: ConflictPolicy::Rename,
        start_mode: StartMode::AddToQueue,
        post_action: Default::default(),
        media_format_id: None,
        subtitle_langs: None,
        audio_only_format: None,
        selected_file_indices: None,
        sequential_torrent: None,
        tags: vec![],
        notes: None,
        page_url: None,
        known_size: None,
    }
}

// ─── Test 1: StartQueue / StopQueue / StartQueue cycle ───────────────────────
//
// With max_parallel=2 and 4 Queued downloads:
//   StartQueue  → starts downloads
//   StopQueue   → 0 Downloading, marks queue stopped
//   StartQueue  → exactly 2 Downloading again, transitions Paused to Queued
//
// FAILS on old code because StartQueue only pumped `Queued` items, leaving
// previously-paused items stuck in Paused forever with 0 downloading.

#[tokio::test]
async fn test_b1_start_stop_start_queue_respects_max_parallel() {
    use std::sync::atomic::Ordering;

    let server = TestServerHandle::start().await;
    // Heavy throttle — downloads must stay in-flight during the test
    server.control.throttle_chunk_delay_ms.store(200, Ordering::SeqCst);

    let tmp = tempfile::tempdir().unwrap();
    let mgr = make_manager(&tmp);

    let qid = "q_sss".to_string();
    mgr.db
        .upsert_queue(&QueueConfig {
            id: qid.clone(),
            name: "SSS Queue".into(),
            max_parallel: 4,
            schedule_id: None,
            speed_limit_bps: None,
        })
        .unwrap();

    let mut ids = Vec::new();
    for i in 1..=4 {
        let url = server.url(&format!("/range/262144?i={i}"));
        let mut req = make_queued_req(&url, &format!("sss_{i}.bin"), &tmp);
        req.queue_id = Some(qid.clone());
        let item = mgr.add_download(req).await.unwrap();
        ids.push(item.id);
    }

    // Start all 4 (max_parallel=4 to get all 4 Downloading)
    mgr.handle_command(CoreCommand::StartQueue { queue_id: qid.clone() })
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;

    let all = mgr.db.list_downloads().unwrap();
    let downloading_p0 = all
        .iter()
        .filter(|d| d.queue_id.as_deref() == Some(&qid) && d.status == DownloadStatus::Downloading)
        .count();
    assert!(downloading_p0 >= 2, "setup: at least 2 must have started, got {downloading_p0}");

    // Now lower max_parallel to 2 so the queue limit applies going forward
    mgr.db
        .upsert_queue(&QueueConfig {
            id: qid.clone(),
            name: "SSS Queue".into(),
            max_parallel: 2,
            schedule_id: None,
            speed_limit_bps: None,
        })
        .unwrap();

    // ── StopQueue → 0 Downloading, all become Paused ─────────────────────────
    mgr.handle_command(CoreCommand::StopQueue { queue_id: qid.clone() })
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;

    let all = mgr.db.list_downloads().unwrap();
    let downloading_p2 = all
        .iter()
        .filter(|d| d.queue_id.as_deref() == Some(&qid) && d.status == DownloadStatus::Downloading)
        .count();
    let paused_p2 = all
        .iter()
        .filter(|d| {
            d.queue_id.as_deref() == Some(&qid)
                && (d.status == DownloadStatus::Paused || d.status == DownloadStatus::Queued)
        })
        .count();
    assert_eq!(downloading_p2, 0, "StopQueue must leave 0 Downloading, got {downloading_p2}");
    assert!(paused_p2 >= 2, "At least 2 must be Paused/Queued after Stop, got {paused_p2}");

    // ── StartQueue again with max_parallel=2 → exactly 2 Downloading ─────────
    mgr.handle_command(CoreCommand::StartQueue { queue_id: qid.clone() })
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;

    let all = mgr.db.list_downloads().unwrap();
    let downloading_p3 = all
        .iter()
        .filter(|d| d.queue_id.as_deref() == Some(&qid) && d.status == DownloadStatus::Downloading)
        .count();
    assert_eq!(
        downloading_p3, 2,
        "Second StartQueue must resume exactly 2 Paused downloads (max_parallel=2), got {downloading_p3}"
    );

    // Cleanup
    for id in ids {
        let _ = mgr
            .handle_command(CoreCommand::CancelDownload { id, delete_partial_file: false })
            .await;
    }
}
