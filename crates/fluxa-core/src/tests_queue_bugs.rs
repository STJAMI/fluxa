// Tests for queue Start/Stop cycle, ResumeAll per-queue limits, and UpdateQueue max_parallel enforcement.
// These tests MUST FAIL on the current code and PASS after the fix.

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
        start_mode: StartMode::AddToQueue, // Queued, not auto-started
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
// With max_parallel=2 and 4 Queued downloads (all throttled to stay in-flight):
//   StartQueue  → exactly 2 Downloading, 2 Queued
//   StopQueue   → 0 Downloading
//   StartQueue  → exactly 2 Downloading again (must resume at least the Paused ones)
//
// FAILS on old code because StartQueue only pumps `Queued` items.
// After StopQueue, the 2 previously-active items are `Paused`; the other 2 that
// were never started are `Queued`. On the second StartQueue, pump_queue starts
// those 2 Queued ones — so the assert of exactly 2 would *pass* incidentally.
//
// To expose the real bug we start ALL 4 first (bypass max_parallel via two
// pump calls), stop them all, then StartQueue — at that point there are 0 Queued
// and 4 Paused; the old pump_queue returns 0 and the assert fails.

#[tokio::test]
async fn test_b1_start_stop_start_queue_respects_max_parallel() {
    use std::sync::atomic::Ordering;

    let server = TestServerHandle::start().await;
    // Heavy throttle — downloads must stay in-flight during the whole test
    server.control.throttle_chunk_delay_ms.store(200, Ordering::SeqCst);

    let tmp = tempfile::tempdir().unwrap();
    let mgr = make_manager(&tmp);

    let qid = "q_sss".to_string();
    mgr.db
        .upsert_queue(&QueueConfig {
            id: qid.clone(),
            name: "SSS Queue".into(),
            max_parallel: 4, // start all 4 first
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
    // Need at least 3 active to make the second StartQueue expose the bug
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
    // OLD CODE: pump_queue only resumes `Queued` items; if all 4 are Paused, it
    // finds 0 Queued items and starts 0 → assertion fails.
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

// ─── Test 2: ResumeAll respects per-queue max_parallel ───────────────────────
//
// With max_parallel=2 and 4 Paused downloads in a queue, ResumeAll must start
// at most 2.
//
// FAILS on old code because ResumeAll calls spawn_download_worker for all
// Paused/Queued downloads regardless of per-queue limits.

#[tokio::test]
async fn test_b2_resume_all_respects_per_queue_max_parallel() {
    use std::sync::atomic::Ordering;

    let server = TestServerHandle::start().await;
    server.control.throttle_chunk_delay_ms.store(200, Ordering::SeqCst);

    let tmp = tempfile::tempdir().unwrap();
    let mgr = make_manager(&tmp);

    let qid = "q_ra".to_string();
    mgr.db
        .upsert_queue(&QueueConfig {
            id: qid.clone(),
            name: "ResumeAll Queue".into(),
            max_parallel: 2,
            schedule_id: None,
            speed_limit_bps: None,
        })
        .unwrap();

    // Add 4 as Queued, start all, stop → 4 Paused
    let mut ids = Vec::new();
    for i in 1..=4 {
        let url = server.url(&format!("/range/262144?i={i}"));
        let mut req = make_queued_req(&url, &format!("ra_{i}.bin"), &tmp);
        req.queue_id = Some(qid.clone());
        // Use max_parallel=4 temporarily to start all 4
        let item = mgr.add_download(req).await.unwrap();
        ids.push(item.id);
    }

    // Temporarily bump max_parallel to 4 to start all items
    mgr.db
        .upsert_queue(&QueueConfig {
            id: qid.clone(),
            name: "ResumeAll Queue".into(),
            max_parallel: 4,
            schedule_id: None,
            speed_limit_bps: None,
        })
        .unwrap();
    mgr.handle_command(CoreCommand::StartQueue { queue_id: qid.clone() })
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;

    // Restore max_parallel=2, then stop → 4 Paused
    mgr.db
        .upsert_queue(&QueueConfig {
            id: qid.clone(),
            name: "ResumeAll Queue".into(),
            max_parallel: 2,
            schedule_id: None,
            speed_limit_bps: None,
        })
        .unwrap();
    mgr.handle_command(CoreCommand::StopQueue { queue_id: qid.clone() })
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;

    // Verify 0 active before ResumeAll
    let all = mgr.db.list_downloads().unwrap();
    let active_before = all
        .iter()
        .filter(|d| d.queue_id.as_deref() == Some(&qid) && d.status == DownloadStatus::Downloading)
        .count();
    assert_eq!(active_before, 0, "setup: must have 0 active before ResumeAll");

    // ── ResumeAll → at most 2 may become Downloading ─────────────────────────
    mgr.handle_command(CoreCommand::ResumeAll).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;

    let all = mgr.db.list_downloads().unwrap();
    let active_after = all
        .iter()
        .filter(|d| d.queue_id.as_deref() == Some(&qid) && d.status == DownloadStatus::Downloading)
        .count();
    assert!(
        active_after <= 2,
        "ResumeAll must respect max_parallel=2, but {active_after} downloads are active"
    );
    assert!(
        active_after >= 1,
        "ResumeAll must start at least 1 download (had paused ones), got {active_after}"
    );

    // Cleanup
    for id in ids {
        let _ = mgr
            .handle_command(CoreCommand::CancelDownload { id, delete_partial_file: false })
            .await;
    }
}

// ─── Test 3: UpdateQueue lowering max_parallel immediately pauses excess ──────
//
// With max_parallel=2 and 2 active downloads, lowering to max_parallel=1 via
// UpsertQueue must immediately pause the excess Downloading download.
//
// FAILS on old code because UpsertQueue just saves to DB; it does not pause
// any currently active downloads.

#[tokio::test]
async fn test_b3_update_queue_lower_max_parallel_reduces_active() {
    use std::sync::atomic::Ordering;

    let server = TestServerHandle::start().await;
    // High throttle — downloads must NOT complete before the assertion
    server.control.throttle_chunk_delay_ms.store(500, Ordering::SeqCst);

    let tmp = tempfile::tempdir().unwrap();
    let mgr = make_manager(&tmp);

    let qid = "q_uq".to_string();
    let q = QueueConfig {
        id: qid.clone(),
        name: "UQ Queue".into(),
        max_parallel: 2,
        schedule_id: None,
        speed_limit_bps: None,
    };
    mgr.db.upsert_queue(&q).unwrap();

    let mut ids = Vec::new();
    for i in 1..=3 {
        let url = server.url(&format!("/range/1048576?i={i}")); // 1 MiB — large enough
        let mut req = make_queued_req(&url, &format!("uq_{i}.bin"), &tmp);
        req.queue_id = Some(qid.clone());
        let item = mgr.add_download(req).await.unwrap();
        ids.push(item.id);
    }

    // StartQueue → 2 active, 1 Queued
    mgr.handle_command(CoreCommand::StartQueue { queue_id: qid.clone() })
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;

    let all = mgr.db.list_downloads().unwrap();
    let active_before = all
        .iter()
        .filter(|d| d.queue_id.as_deref() == Some(&qid) && d.status == DownloadStatus::Downloading)
        .count();
    assert_eq!(active_before, 2, "setup: must have exactly 2 active before update, got {active_before}");

    // ── UpsertQueue lowering max_parallel 2→1 ────────────────────────────────
    // OLD CODE: just saves to DB; the 2 active downloads keep running.
    let updated_q = QueueConfig {
        id: qid.clone(),
        name: "UQ Queue".into(),
        max_parallel: 1,
        schedule_id: None,
        speed_limit_bps: None,
    };
    mgr.handle_command(CoreCommand::UpsertQueue(updated_q))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;

    let all = mgr.db.list_downloads().unwrap();
    let active_after = all
        .iter()
        .filter(|d| d.queue_id.as_deref() == Some(&qid) && d.status == DownloadStatus::Downloading)
        .count();
    assert_eq!(
        active_after, 1,
        "After lowering max_parallel to 1, exactly 1 must remain Downloading; got {active_after}"
    );

    // Cleanup
    for id in ids {
        let _ = mgr
            .handle_command(CoreCommand::CancelDownload { id, delete_partial_file: false })
            .await;
    }
}
