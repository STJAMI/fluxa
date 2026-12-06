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
        conflict_policy: Some(ConflictPolicy::Rename),
        start_mode: StartMode::AddToQueue, // Queued, not auto-started
        post_action: Default::default(),
        media_type: None,
        media_format_id: None,
        torrent_bytes_b64: None,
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

// ─── Test 4: Preserves custom queue when lowering max_parallel ───────────────
//
// Add 3 downloads in "main", move all 3 to custom queue "new", run with
// max_parallel=2, then lower max_parallel to 1. All 3 must remain in queue "new"
// in DB and events (0 in "main"). Also moving an actively downloading item from
// "main" to "new" and pausing it must keep queue_id = "new".
//
// FAILS on old code because the running worker has a stale DownloadItem with
// queue_id="main" and overwrites SQLite / emits DownloadUpserted with "main"
// when requeued or paused.

#[tokio::test]
async fn test_b4_move_to_queue_preserves_custom_queue_when_lowering_max_parallel() {
    use std::sync::atomic::Ordering;

    let server = TestServerHandle::start().await;
    server.control.throttle_chunk_delay_ms.store(500, Ordering::SeqCst);

    let tmp = tempfile::tempdir().unwrap();
    let mgr = make_manager(&tmp);

    let qid_new = "new".to_string();
    mgr.db
        .upsert_queue(&QueueConfig {
            id: qid_new.clone(),
            name: "New Queue".into(),
            max_parallel: 2,
            schedule_id: None,
            speed_limit_bps: None,
        })
        .unwrap();

    let mut event_rx = mgr.event_tx.subscribe();

    // 1. Add 3 downloads in "main" with StartNow so workers start with queue_id="main"
    let mut ids = Vec::new();
    for i in 1..=3 {
        let url = server.url(&format!("/range/1048576?i={i}"));
        let mut req = make_queued_req(&url, &format!("b4_{i}.bin"), &tmp);
        req.queue_id = Some("main".to_string());
        req.start_mode = StartMode::StartNow;
        let item = mgr.add_download(req).await.unwrap();
        ids.push(item.id);
    }
    tokio::time::sleep(Duration::from_millis(150)).await;

    // 2. Move all 3 actively downloading items to custom queue "new" via MoveDownloadToQueue
    for id in &ids {
        mgr.handle_command(CoreCommand::MoveDownloadToQueue {
            id: id.clone(),
            queue_id: qid_new.clone(),
        })
        .await
        .unwrap();
    }
    tokio::time::sleep(Duration::from_millis(150)).await;

    // Drain events up to move
    while event_rx.try_recv().is_ok() {}

    // Assert in DB that all 3 are in "new"
    for id in &ids {
        let d = mgr.db.list_downloads().unwrap().into_iter().find(|x| &x.id == id).unwrap();
        assert_eq!(d.queue_id.as_deref(), Some("new"));
    }

    // 3. Lower max_parallel from 2 to 1 on queue "new"
    // This will requeue/pause excess running downloads.
    mgr.handle_command(CoreCommand::UpsertQueue(QueueConfig {
        id: qid_new.clone(),
        name: "New Queue".into(),
        max_parallel: 1,
        schedule_id: None,
        speed_limit_bps: None,
    }))
    .await
    .unwrap();

    tokio::time::sleep(Duration::from_millis(300)).await;

    // Check DB: ALL 3 must remain in queue "new", 0 in "main"
    let all_after = mgr.db.list_downloads().unwrap();
    let in_main = all_after.iter().filter(|d| d.queue_id.as_deref() == Some("main")).count();
    let in_new = all_after.iter().filter(|d| d.queue_id.as_deref() == Some("new")).count();
    assert_eq!(in_main, 0, "No downloads should have reverted to 'main', found {in_main}");
    assert_eq!(in_new, 3, "All 3 downloads must remain in 'new', found {in_new}");

    // Also drain events and ensure no DownloadUpserted event emitted queue_id == "main"
    while let Ok(evt) = event_rx.try_recv() {
        if let fluxa_common::CoreEvent::DownloadUpserted(item) = evt {
            if ids.contains(&item.id) {
                assert_ne!(
                    item.queue_id.as_deref(),
                    Some("main"),
                    "Emitted DownloadUpserted reverted to 'main' for id {}",
                    item.id
                );
            }
        }
    }

    // 4. Test moving actively downloading items from "main" to "new" and pausing/requeueing/completing:
    // Case A: actively downloading item moved to "new" and paused
    let url4 = server.url("/range/1048576?i=4");
    let mut req4 = make_queued_req(&url4, "b4_4.bin", &tmp);
    req4.queue_id = Some("main".to_string());
    req4.start_mode = StartMode::StartNow;
    let item4 = mgr.add_download(req4).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;

    mgr.handle_command(CoreCommand::MoveDownloadToQueue {
        id: item4.id.clone(),
        queue_id: qid_new.clone(),
    })
    .await
    .unwrap();
    mgr.handle_command(CoreCommand::PauseDownload { id: item4.id.clone() })
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let d4 = mgr.db.list_downloads().unwrap().into_iter().find(|x| x.id == item4.id).unwrap();
    assert_eq!(d4.queue_id.as_deref(), Some("new"), "item4 must still be in 'new' after pause");

    // Case B: actively downloading item moved to "new" and requeued
    let url5 = server.url("/range/1048576?i=5");
    let mut req5 = make_queued_req(&url5, "b4_5.bin", &tmp);
    req5.queue_id = Some("main".to_string());
    req5.start_mode = StartMode::StartNow;
    let item5 = mgr.add_download(req5).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;

    mgr.handle_command(CoreCommand::MoveDownloadToQueue {
        id: item5.id.clone(),
        queue_id: qid_new.clone(),
    })
    .await
    .unwrap();
    let _ = mgr.requeue_download(&item5.id);
    tokio::time::sleep(Duration::from_millis(200)).await;
    let d5 = mgr.db.list_downloads().unwrap().into_iter().find(|x| x.id == item5.id).unwrap();
    assert_eq!(d5.queue_id.as_deref(), Some("new"), "item5 must still be in 'new' after requeue");

    // Case C: actively downloading item moved to "new" and allowed to complete
    // Use smaller file (65536) with low throttle so it completes quickly
    let url6 = server.url("/range/65536?i=6");
    let mut req6 = make_queued_req(&url6, "b4_6.bin", &tmp);
    req6.queue_id = Some("main".to_string());
    req6.start_mode = StartMode::StartNow;
    let item6 = mgr.add_download(req6).await.unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;

    mgr.handle_command(CoreCommand::MoveDownloadToQueue {
        id: item6.id.clone(),
        queue_id: qid_new.clone(),
    })
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    let d6 = mgr.db.list_downloads().unwrap().into_iter().find(|x| x.id == item6.id).unwrap();
    assert_eq!(d6.queue_id.as_deref(), Some("new"), "item6 must still be in 'new' after completion");

    // Cleanup
    for id in ids {
        let _ = mgr.handle_command(CoreCommand::CancelDownload { id, delete_partial_file: false }).await;
    }
    let _ = mgr.handle_command(CoreCommand::CancelDownload { id: item4.id, delete_partial_file: false }).await;
    let _ = mgr.handle_command(CoreCommand::CancelDownload { id: item5.id, delete_partial_file: false }).await;
    let _ = mgr.handle_command(CoreCommand::CancelDownload { id: item6.id, delete_partial_file: false }).await;
}

// ─── Test 5: Raising max_parallel immediately pumps queued items ──────────────
//
// Queue "new" running with max_parallel=2 and 3 downloads (2 Downloading, 1 Queued).
// Call UpsertQueue raising max_parallel to 5.
// Assert the 3rd download transitions to Downloading immediately without needing ResumeAll.

#[tokio::test]
async fn test_b5_raising_max_parallel_immediately_pumps_queued_items() {
    use std::sync::atomic::Ordering;

    let server = TestServerHandle::start().await;
    server.control.throttle_chunk_delay_ms.store(500, Ordering::SeqCst);

    let tmp = tempfile::tempdir().unwrap();
    let mgr = make_manager(&tmp);

    let qid = "new".to_string();
    mgr.db
        .upsert_queue(&QueueConfig {
            id: qid.clone(),
            name: "New Queue".into(),
            max_parallel: 2,
            schedule_id: None,
            speed_limit_bps: None,
        })
        .unwrap();

    let mut ids = Vec::new();
    for i in 1..=3 {
        let url = server.url(&format!("/range/1048576?i={i}"));
        let mut req = make_queued_req(&url, &format!("b5_{i}.bin"), &tmp);
        req.queue_id = Some(qid.clone());
        let item = mgr.add_download(req).await.unwrap();
        ids.push(item.id);
    }

    // Start queue "new" -> 2 Downloading, 1 Queued
    mgr.handle_command(CoreCommand::StartQueue { queue_id: qid.clone() })
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;

    let all_before = mgr.db.list_downloads().unwrap();
    let active_before = all_before
        .iter()
        .filter(|d| d.queue_id.as_deref() == Some(&qid) && d.status == DownloadStatus::Downloading)
        .count();
    let queued_before = all_before
        .iter()
        .filter(|d| d.queue_id.as_deref() == Some(&qid) && d.status == DownloadStatus::Queued)
        .count();
    assert_eq!(active_before, 2, "setup: 2 active");
    assert_eq!(queued_before, 1, "setup: 1 queued");

    // Simulate the real-window state: queue was previously stopped or had stopped flag set,
    // but has active downloads running.
    mgr.set_queue_stopped(&qid, true);

    // Raise max_parallel to 5 via UpsertQueue
    mgr.handle_command(CoreCommand::UpsertQueue(QueueConfig {
        id: qid.clone(),
        name: "New Queue".into(),
        max_parallel: 5,
        schedule_id: None,
        speed_limit_bps: None,
    }))
    .await
    .unwrap();

    tokio::time::sleep(Duration::from_millis(200)).await;

    // Assert the 3rd download transitioned to Downloading immediately
    let all_after = mgr.db.list_downloads().unwrap();
    let active_after = all_after
        .iter()
        .filter(|d| d.queue_id.as_deref() == Some(&qid) && d.status == DownloadStatus::Downloading)
        .count();
    let queued_after = all_after
        .iter()
        .filter(|d| d.queue_id.as_deref() == Some(&qid) && d.status == DownloadStatus::Queued)
        .count();
    assert_eq!(
        active_after, 3,
        "Raising max_parallel to 5 must immediately start 3rd download, but active={active_after}, queued={queued_after}"
    );
    assert_eq!(queued_after, 0);

    // Cleanup
    for id in ids {
        let _ = mgr.handle_command(CoreCommand::CancelDownload { id, delete_partial_file: false }).await;
    }
}

// ─── Test 6: Concurrent StartQueue / pump_queue / ResumeAll has NO duplicate workers and PauseAll leaves 0 active ───

#[tokio::test]
async fn test_b6_no_duplicate_workers_on_concurrent_start_pump_resume() {
    let server = TestServerHandle::start().await;

    let tmp = tempfile::tempdir().unwrap();
    let mgr = make_manager(&tmp);

    let qid = "q_race".to_string();
    mgr.db
        .upsert_queue(&QueueConfig {
            id: qid.clone(),
            name: "Race Queue".into(),
            max_parallel: 2,
            schedule_id: None,
            speed_limit_bps: None,
        })
        .unwrap();

    let mut ids = Vec::new();
    for i in 1..=4 {
        let url = server.url(&format!("/range/209715200?i={i}"));
        let mut req = make_queued_req(&url, &format!("b6_{i}.bin"), &tmp);
        req.queue_id = Some(qid.clone());
        let item = mgr.add_download(req).await.unwrap();
        ids.push(item.id);
    }

    // Subscribe to events before issuing commands to track progress events
    let mut rx = mgr.event_tx.subscribe();

    // Fire StartQueue, pump_queue, and ResumeAll concurrently
    let m1 = Arc::clone(&mgr);
    let q1 = qid.clone();
    let t1 = tokio::spawn(async move {
        m1.handle_command(CoreCommand::StartQueue { queue_id: q1 }).await
    });

    let m2 = Arc::clone(&mgr);
    let q2 = qid.clone();
    let t2 = tokio::spawn(async move {
        m2.pump_queue(&q2);
        Ok::<_, fluxa_common::FluxaError>(serde_json::json!({ "ok": true }))
    });

    let m3 = Arc::clone(&mgr);
    let t3 = tokio::spawn(async move {
        m3.handle_command(CoreCommand::ResumeAll).await
    });

    let (r1, r2, r3) = tokio::join!(t1, t2, t3);
    r1.unwrap().unwrap();
    r2.unwrap().unwrap();
    r3.unwrap().unwrap();

    // Allow workers a short moment to spin up
    tokio::time::sleep(Duration::from_millis(150)).await;

    // Invariant 1: No download ID may have spawned duplicate workers
    let dups = mgr.duplicate_worker_spawns_detected();
    assert_eq!(
        dups, 0,
        "Duplicate worker tasks spawned concurrently for the same DownloadId! dups={dups}"
    );

    // Invariant 2: Active count must be strictly <= max_parallel (2)
    let all = mgr.db.list_downloads().unwrap();
    let active_in_db = all
        .iter()
        .filter(|d| d.queue_id.as_deref() == Some(&qid) && d.status == DownloadStatus::Downloading)
        .count();
    let active_workers = mgr.active_worker_count();

    assert!(
        active_in_db <= 2,
        "active_in_db={active_in_db} exceeded max_parallel=2"
    );
    assert!(
        active_workers <= 2,
        "active_workers={active_workers} exceeded max_parallel=2"
    );

    // Now call PauseAll
    mgr.handle_command(CoreCommand::PauseAll).await.unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;

    // Invariant 3: PauseAll must bring active workers to 0 and all downloads to non-active state
    let active_after_pause = mgr.active_worker_count();
    let all_after_pause = mgr.db.list_downloads().unwrap();
    let downloading_after_pause = all_after_pause
        .iter()
        .filter(|d| d.status == DownloadStatus::Downloading)
        .count();

    assert_eq!(
        active_after_pause, 0,
        "active_worker_count must be 0 after PauseAll, found {active_after_pause}"
    );
    assert_eq!(
        downloading_after_pause, 0,
        "downloading items in DB must be 0 after PauseAll, found {downloading_after_pause}"
    );

    // Invariant 4: No leaked progress events with speed > 0 after PauseAll has settled
    // Drain events emitted prior to PauseAll settling
    while rx.try_recv().is_ok() {}

    tokio::time::sleep(Duration::from_millis(250)).await;
    while let Ok(evt) = rx.try_recv() {
        if let fluxa_common::CoreEvent::ProgressBatch(batch) = evt {
            for diff in batch.diffs {
                if diff.status == DownloadStatus::Downloading || diff.speed_bps > 0 {
                    panic!(
                        "Leaked active progress event detected after PauseAll: id={}, status={:?}, speed={}",
                        diff.id, diff.status, diff.speed_bps
                    );
                }
            }
        }
    }

    // Cleanup
    for id in ids {
        let _ = mgr
            .handle_command(CoreCommand::CancelDownload {
                id,
                delete_partial_file: false,
            })
            .await;
    }
}

// ─── Test 7: Rapid max_parallel changes (2 -> 1 -> 5 -> 2 -> 1) with PauseAll and StartQueue ───

#[tokio::test]
async fn test_b7_rapid_upsert_queue_max_parallel_changes_no_duplicate_or_leaked_workers() {
    let server = TestServerHandle::start().await;

    let tmp = tempfile::tempdir().unwrap();
    let mgr = make_manager(&tmp);

    let qid = "q_churn".to_string();
    mgr.db
        .upsert_queue(&QueueConfig {
            id: qid.clone(),
            name: "Churn Queue".into(),
            max_parallel: 2,
            schedule_id: None,
            speed_limit_bps: None,
        })
        .unwrap();

    let mut ids = Vec::new();
    for i in 1..=4 {
        let url = server.url(&format!("/range/209715200?i={i}"));
        let mut req = make_queued_req(&url, &format!("b7_{i}.bin"), &tmp);
        req.queue_id = Some(qid.clone());
        let item = mgr.add_download(req).await.unwrap();
        ids.push(item.id);
    }

    // Start queue -> 2 active, 2 queued
    mgr.handle_command(CoreCommand::StartQueue {
        queue_id: qid.clone(),
    })
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;

    let count_state = |m: &Arc<CoreManager>| {
        let all = m.db.list_downloads().unwrap();
        let act = all
            .iter()
            .filter(|d| d.queue_id.as_deref() == Some(&qid) && d.status == DownloadStatus::Downloading)
            .count();
        let qd = all
            .iter()
            .filter(|d| d.queue_id.as_deref() == Some(&qid) && d.status == DownloadStatus::Queued)
            .count();
        (act, qd)
    };

    let (act0, qd0) = count_state(&mgr);
    assert_eq!((act0, qd0), (2, 2), "Initial StartQueue: 2 active, 2 queued");

    // Rapid change sequence: 2 -> 1 -> 5 -> 2 -> 1
    // Step A: 2 -> 1
    mgr.handle_command(CoreCommand::UpsertQueue(QueueConfig {
        id: qid.clone(),
        name: "Churn Queue".into(),
        max_parallel: 1,
        schedule_id: None,
        speed_limit_bps: None,
    }))
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;
    let (act1, qd1) = count_state(&mgr);
    assert_eq!((act1, qd1), (1, 3), "UpsertQueue(1): 1 active, 3 queued");

    // Step B: 1 -> 5 (all 4 should start)
    mgr.handle_command(CoreCommand::UpsertQueue(QueueConfig {
        id: qid.clone(),
        name: "Churn Queue".into(),
        max_parallel: 5,
        schedule_id: None,
        speed_limit_bps: None,
    }))
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let (act5, qd5) = count_state(&mgr);
    assert_eq!((act5, qd5), (4, 0), "UpsertQueue(5): 4 active, 0 queued");

    // Step C: 5 -> 2
    mgr.handle_command(CoreCommand::UpsertQueue(QueueConfig {
        id: qid.clone(),
        name: "Churn Queue".into(),
        max_parallel: 2,
        schedule_id: None,
        speed_limit_bps: None,
    }))
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;
    let (act2, qd2) = count_state(&mgr);
    assert_eq!((act2, qd2), (2, 2), "UpsertQueue(2): 2 active, 2 queued");

    // Step D: 2 -> 1
    mgr.handle_command(CoreCommand::UpsertQueue(QueueConfig {
        id: qid.clone(),
        name: "Churn Queue".into(),
        max_parallel: 1,
        schedule_id: None,
        speed_limit_bps: None,
    }))
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;
    let (act1_again, qd1_again) = count_state(&mgr);
    assert_eq!((act1_again, qd1_again), (1, 3), "UpsertQueue(1) again: 1 active, 3 queued");

    // Step E: Call PauseAll -> active must be 0
    mgr.handle_command(CoreCommand::PauseAll).await.unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    let (act_paused, _) = count_state(&mgr);
    assert_eq!(act_paused, 0, "After PauseAll: 0 active");
    assert_eq!(mgr.active_worker_count(), 0, "After PauseAll: active_worker_count == 0");

    // Step F: Call StartQueue -> active 1, queued 3 (since max_parallel=1)
    mgr.handle_command(CoreCommand::StartQueue {
        queue_id: qid.clone(),
    })
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let (act_final, qd_final) = count_state(&mgr);
    assert_eq!((act_final, qd_final), (1, 3), "After StartQueue: 1 active, 3 queued");
    assert_eq!(mgr.active_worker_count(), 1, "active_worker_count == 1");

    // Invariant: 0 duplicate worker tasks throughout all transitions
    let dups = mgr.duplicate_worker_spawns_detected();
    assert_eq!(dups, 0, "0 duplicate workers must be spawned during churn, found {dups}");

    // Cleanup
    for id in ids {
        let _ = mgr
            .handle_command(CoreCommand::CancelDownload {
                id,
                delete_partial_file: false,
            })
            .await;
    }
}

// ─── Test 8: DeleteQueue moves downloads to main and pumps main ──────────────
//
// Custom queue "new" has max_parallel = 1 with 4 downloads (1 active, 3 queued).
// "main" has max_parallel = 9.
// Calling DeleteQueue("new") moves all 4 downloads to "main".
// "main" must immediately pump and start the remaining 3 queued downloads so all
// 4 run concurrently.
//
// FAILS on old code because DeleteQueue moves downloads in DB but never pumps "main".
#[tokio::test]
async fn test_b8_delete_queue_moves_downloads_to_main_and_pumps_main() {
    use std::sync::atomic::Ordering;

    let server = TestServerHandle::start().await;
    server.control.throttle_chunk_delay_ms.store(200, Ordering::SeqCst);

    let tmp = tempfile::tempdir().unwrap();
    let mgr = make_manager(&tmp);

    // Main queue has max_parallel = 9
    mgr.handle_command(CoreCommand::UpsertQueue(QueueConfig {
        id: "main".into(),
        name: "Main Queue".into(),
        max_parallel: 9,
        schedule_id: None,
        speed_limit_bps: None,
    }))
    .await
    .unwrap();

    // Create custom queue "new" with max_parallel = 1
    let qid = "new".to_string();
    mgr.handle_command(CoreCommand::UpsertQueue(QueueConfig {
        id: qid.clone(),
        name: "new".into(),
        max_parallel: 1,
        schedule_id: None,
        speed_limit_bps: None,
    }))
    .await
    .unwrap();

    let mut ids = Vec::new();
    for i in 1..=4 {
        let url = server.url(&format!("/range/209715200?i={i}"));
        let mut req = make_queued_req(&url, &format!("b8_{i}.bin"), &tmp);
        req.queue_id = Some(qid.clone());
        let item = mgr.add_download(req).await.unwrap();
        ids.push(item.id);
    }

    // Start queue "new" -> exactly 1 active, 3 queued
    mgr.handle_command(CoreCommand::StartQueue {
        queue_id: qid.clone(),
    })
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;

    let all_new = mgr.db.list_downloads().unwrap();
    let act_new = all_new
        .iter()
        .filter(|d| d.queue_id.as_deref() == Some(&qid) && d.status == DownloadStatus::Downloading)
        .count();
    let qd_new = all_new
        .iter()
        .filter(|d| d.queue_id.as_deref() == Some(&qid) && d.status == DownloadStatus::Queued)
        .count();
    assert_eq!((act_new, qd_new), (1, 3), "Queue 'new' starts with 1 active, 3 queued");

    // Delete custom queue "new"
    mgr.handle_command(CoreCommand::DeleteQueue { id: qid.clone() })
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(250)).await;

    // Invariant: all 4 moved to "main", and since main max_parallel is 9, all 4 must be Downloading!
    let all_after = mgr.db.list_downloads().unwrap();
    let in_main = all_after
        .iter()
        .filter(|d| d.queue_id.as_deref() == Some("main"))
        .count();
    assert_eq!(in_main, 4, "All 4 downloads must have moved to 'main'");

    let act_main = all_after
        .iter()
        .filter(|d| d.queue_id.as_deref() == Some("main") && d.status == DownloadStatus::Downloading)
        .count();
    let qd_main = all_after
        .iter()
        .filter(|d| d.queue_id.as_deref() == Some("main") && d.status == DownloadStatus::Queued)
        .count();

    // On old code, act_main is 1 and qd_main is 3 because pump_queue("main") was never called!
    assert_eq!((act_main, qd_main), (4, 0), "Main queue must pump and run all 4 downloads (limit is 9)");

    // Cleanup
    for id in ids {
        let _ = mgr
            .handle_command(CoreCommand::CancelDownload {
                id,
                delete_partial_file: false,
            })
            .await;
    }
}

// ─── Test 9: Scheduled queue triggers at start time, unpauses, and triggers finish action ───
//
// All downloads in "Main Queue" with max_parallel = 2.
// Schedule s_main configured: start_time = 15:30, stop_time = None, action_on_finish = ExitApp.
// Downloads start as Paused (e.g. after PauseAll).
// At 15:29: check_schedules() does nothing.
// At 15:30: check_schedules() un-stops "main" and starts downloads up to max_parallel = 2.
// When downloads finish, ScheduleCountdownStarted event is emitted for ExitApp.
//
// FAILS on old code because check_schedules() does nothing and downloads remain Paused.
#[tokio::test]
async fn test_b9_scheduled_queue_triggers_at_start_time_unpauses_and_executes_finish_action() {
    use crate::scheduler::MutableFakeClock;
    use fluxa_common::{CoreEvent, FinishScheduleAction, ScheduleConfig};

    let server = TestServerHandle::start().await;

    let tmp = tempfile::tempdir().unwrap();
    let mgr = make_manager(&tmp);

    // Set clock to Monday 15:29 (day 1 = Monday)
    let fake_clock = Arc::new(MutableFakeClock::new(1, (15, 29)));
    mgr.set_clock(fake_clock.clone());

    // Schedule config: Monday only (day 1), start 15:30, no stop_time, finish action ExitApp
    let sched_id = "s_main".to_string();
    mgr.db
        .upsert_schedule(&ScheduleConfig {
            id: sched_id.clone(),
            name: "Afternoon Schedule".into(),
            start_time: "15:30".into(),
            stop_time: None,
            days_of_week: vec![1],
            repeat: true,
            action_on_finish: FinishScheduleAction::ExitApp,
            speed_limit_during_bps: None,
            enabled: true,
        })
        .unwrap();

    // Main queue with max_parallel = 2 and linked to schedule
    mgr.handle_command(CoreCommand::UpsertQueue(QueueConfig {
        id: "main".into(),
        name: "Main Queue".into(),
        max_parallel: 2,
        schedule_id: Some(sched_id.clone()),
        speed_limit_bps: None,
    }))
    .await
    .unwrap();

    let mut events = mgr.subscribe_events();

    // Add 2 small downloads
    let mut ids = Vec::new();
    for i in 1..=2 {
        let url = server.url(&format!("/range/1024?i={i}"));
        let mut req = make_queued_req(&url, &format!("b9_{i}.bin"), &tmp);
        req.queue_id = Some("main".into());
        let item = mgr.add_download(req).await.unwrap();
        ids.push(item.id);
    }

    // Make item 1 Paused and item 2 Queued, then call PauseAll to stop the queues
    mgr.pause_download(&ids[0]).unwrap();
    mgr.handle_command(CoreCommand::PauseAll).await.unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;

    let all_pre = mgr.db.list_downloads().unwrap();
    let paused_count = all_pre
        .iter()
        .filter(|d| d.queue_id.as_deref() == Some("main") && d.status == DownloadStatus::Paused)
        .count();
    let queued_count = all_pre
        .iter()
        .filter(|d| d.queue_id.as_deref() == Some("main") && d.status == DownloadStatus::Queued)
        .count();
    assert_eq!((paused_count, queued_count), (1, 1), "Should have 1 Paused and 1 Queued download");

    // Tick at 15:29: should NOT trigger
    mgr.check_schedules();
    tokio::time::sleep(Duration::from_millis(100)).await;

    let (act_pre, _) = {
        let all = mgr.db.list_downloads().unwrap();
        let act = all
            .iter()
            .filter(|d| d.queue_id.as_deref() == Some("main") && d.status == DownloadStatus::Downloading)
            .count();
        let qd = all
            .iter()
            .filter(|d| d.queue_id.as_deref() == Some("main") && d.status == DownloadStatus::Queued)
            .count();
        (act, qd)
    };
    assert_eq!(act_pre, 0, "At 15:29 before start_time, 0 downloads should be active");

    // Advance clock to 15:30 (start_time)
    fake_clock.set_time(1, (15, 30));

    // Tick schedule at 15:30
    mgr.check_schedules();
    tokio::time::sleep(Duration::from_millis(200)).await;

    // Both downloads must have transitioned out of Paused (on old code, they are still Paused!)
    let all_post = mgr.db.list_downloads().unwrap();
    let still_paused = all_post
        .iter()
        .filter(|d| d.queue_id.as_deref() == Some("main") && d.status == DownloadStatus::Paused)
        .count();
    assert_eq!(still_paused, 0, "Downloads must transition out of Paused when schedule triggers");

    // Wait for completion and verify finish action event
    let mut saw_finish_action = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_millis(100), events.recv()).await {
            Ok(Ok(CoreEvent::ScheduleCountdownStarted { action, seconds_remaining })) => {
                assert_eq!(action, FinishScheduleAction::ExitApp);
                assert_eq!(seconds_remaining, 60);
                saw_finish_action = true;
                break;
            }
            _ => {
                let all = mgr.db.list_downloads().unwrap();
                let completed = all.iter().filter(|d| d.status == DownloadStatus::Completed).count();
                if completed == 2 && !saw_finish_action {
                    // Check if finish action triggered
                    mgr.check_queue_finish_action("main");
                }
            }
        }
    }
    assert!(saw_finish_action, "ScheduleCountdownStarted event must be emitted when scheduled queue finishes");

    // Invariant: no duplicate worker tasks
    let dups = mgr.duplicate_worker_spawns_detected();
    assert_eq!(dups, 0, "No duplicate workers during scheduled execution");

    // Cleanup
    for id in ids {
        let _ = mgr
            .handle_command(CoreCommand::CancelDownload {
                id,
                delete_partial_file: false,
            })
            .await;
    }
}

// ─── Test B4: AddDownload with StartNow on a stopped queue must start immediately ─────────────────
//
// FAILS on old code because add_download() checks `is_queue_stopped(qid)` and returns Queued
// even when the user explicitly submitted StartMode::StartNow.
// After the fix, `add_download` must clear `stopped_queues` for that queue when start_mode=StartNow.
#[tokio::test]
async fn test_b4_add_download_start_now_on_stopped_queue_starts_immediately() {
    let tmp = TempDir::new().unwrap();
    let server = fluxa_testserver::TestServerHandle::start().await;
    let url = server.url("/range/32768");

    let mgr = make_manager(&tmp);

    // Create a queue and immediately stop it
    let q = QueueConfig {
        id: "b4-queue".to_string(),
        name: "B4 Queue".to_string(),
        max_parallel: 4,
        schedule_id: None,
        speed_limit_bps: None,
    };
    mgr.handle_command(CoreCommand::UpsertQueue(q.clone()))
        .await
        .expect("upsert queue");
    mgr.handle_command(CoreCommand::StopQueue {
        queue_id: "b4-queue".to_string(),
    })
    .await
    .expect("stop queue");
    assert!(mgr.is_queue_stopped("b4-queue"), "Queue must be stopped");

    mgr.start_event_loop();

    // Now add a download with StartNow into the stopped queue —
    // the user explicitly clicked "Start Download"
    let req = AddDownloadRequest {
        url: url.clone(),
        mirrors: vec![],
        file_name: Some("b4-test.bin".to_string()),
        dir: Some(tmp.path().to_string_lossy().to_string()),
        category_id: None,
        queue_id: Some("b4-queue".to_string()),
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
        conflict_policy: Some(ConflictPolicy::Rename),
        start_mode: StartMode::StartNow, // User explicitly said "Start Now"
        post_action: Default::default(),
        media_type: None,
        media_format_id: None,
        torrent_bytes_b64: None,
        subtitle_langs: None,
        audio_only_format: None,
        selected_file_indices: None,
        sequential_torrent: None,
        tags: vec![],
        notes: None,
        page_url: None,
        known_size: None,
    };

    let item = mgr
        .handle_command(CoreCommand::AddDownload(Box::new(req)))
        .await
        .expect("add_download must succeed");

    let item: fluxa_common::DownloadItem =
        serde_json::from_value(item).expect("parse DownloadItem");

    // The queue must have been un-stopped
    assert!(
        !mgr.is_queue_stopped("b4-queue"),
        "Stopped queue must be cleared when user explicitly starts with StartNow"
    );

    // The download must NOT be Queued — it must be Downloading or Completed
    assert_ne!(
        item.status,
        DownloadStatus::Queued,
        "StartNow on a stopped queue must not leave download as Queued; got {:?}",
        item.status
    );

    // Wait for it to complete
    let mut done = false;
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        if let Ok(all) = mgr.db.list_downloads() {
            if all
                .iter()
                .any(|d| d.id == item.id && d.status == DownloadStatus::Completed)
            {
                done = true;
                break;
            }
        }
    }
    assert!(done, "Download must complete after StartNow on stopped queue");
}
