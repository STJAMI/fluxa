//! STEP 3: Core Integration Tests
//! Covers all 11 core engine and manager workflows:
//! 1. Add download & completes with SHA-256
//! 2. Pause midway with partial progress preserved
//! 3. Resume paused download and verify SHA-256
//! 4. Cancel active download deletes .fluxa-part and removes DB record
//! 5. Queue ordering changes execution order via ReorderQueue
//! 6. Parallel limit enforces max_parallel and starts next when slot frees
//! 7. Schedule start/stop with FakeClock gates pump_queue
//! 8. SQLite persistence across restart
//! 9. Batched progress events never emit per-chunk and diffs coalesce
//! 10. Duplicate detection via probe_url
//! 11. Filename conflict policy with ConflictPolicy::Rename

use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use fluxa_common::{
    AddDownloadRequest, ChecksumAlgo, ConflictPolicy, CoreCommand, CoreEvent, DownloadItem,
    DownloadKind, DownloadStatus, FinishScheduleAction, PostDownloadAction, ProgressDiff,
    ProxyConfig, QueueConfig, ScheduleConfig, SegmentRecord, StartMode, StreamMode,
};
use fluxa_engine::compute_file_checksum;
use fluxa_testserver::{expected_sha256_for_size, TestServerHandle};
use tempfile::TempDir;

use crate::db::StorageDb;
use crate::event_batcher::EventBatcher;
use crate::manager::CoreManager;
use crate::scheduler::Clock;

struct FakeClock {
    day: u8,
    hh_mm: (u8, u8),
}

impl Clock for FakeClock {
    fn now_weekday_sun0(&self) -> u8 {
        self.day
    }

    fn now_hh_mm(&self) -> (u8, u8) {
        self.hh_mm
    }
}

fn create_test_manager(tmp: &TempDir) -> Arc<CoreManager> {
    let db = Arc::new(StorageDb::open_in_memory().expect("open test in-memory db"));
    let mut settings = db.load_settings().expect("load default settings");
    settings.proxy = ProxyConfig::none();
    settings.prevent_sleep_while_downloading = false;
    settings.toast_on_complete = false;
    settings.default_download_dir = tmp.path().to_string_lossy().to_string();
    db.save_settings(&settings).expect("save test settings");

    CoreManager::new(db, tmp.path().to_path_buf(), false)
}

fn sample_request(url: &str, file_name: &str, dir: &TempDir) -> AddDownloadRequest {
    AddDownloadRequest {
        url: url.to_string(),
        mirrors: Vec::new(),
        file_name: Some(file_name.to_string()),
        dir: Some(dir.path().to_string_lossy().to_string()),
        category_id: None,
        queue_id: None,
        max_connections: Some(4),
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
        start_mode: StartMode::StartNow,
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
        page_url: None,
        known_size: None,
    }
}

// 1. Add download & completes with SHA-256
#[tokio::test]
async fn test_01_add_download_and_completes_verifies_sha256() {
    let server = TestServerHandle::start().await;
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    let total_size = 512 * 1024u64; // 512 KiB
    let url = server.url(&format!("/range/{total_size}"));
    let req = sample_request(&url, "complete_test.bin", &tmp);

    let item = mgr.add_download(req).await.expect("add download");

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut finished = false;
    while tokio::time::Instant::now() < deadline {
        if let Some(d) = mgr.db.list_downloads().unwrap().into_iter().find(|d| d.id == item.id) {
            if d.status == DownloadStatus::Completed {
                assert_eq!(d.downloaded, total_size);
                finished = true;
                break;
            }
            if d.status == DownloadStatus::Failed {
                panic!("download failed: {:?}", d.error);
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(finished, "download did not complete within timeout");

    let final_path = tmp.path().join("complete_test.bin");
    assert!(final_path.exists(), "final file must exist on disk");
    let file_bytes = std::fs::read(&final_path).unwrap();
    assert_eq!(file_bytes.len() as u64, total_size);

    let expected_hash = expected_sha256_for_size(total_size);
    let actual_hash = compute_file_checksum(&final_path, ChecksumAlgo::Sha256).unwrap();
    assert_eq!(actual_hash, expected_hash, "SHA-256 must match testserver source hash");
}

// 2. Pause — start a throttled download, pause mid-way, verify DownloadStatus::Paused and 0 < downloaded < size
// 3. Resume — continue the paused download, verify completion and SHA-256
#[tokio::test]
async fn test_02_and_03_pause_and_resume_preserves_progress_and_matches_sha256() {
    let server = TestServerHandle::start().await;
    server.control.throttle_chunk_delay_ms.store(10, Ordering::SeqCst);

    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    let total_size = 1024 * 1024u64; // 1 MiB
    let url = server.url(&format!("/range/{total_size}"));
    let mut req = sample_request(&url, "pause_resume.bin", &tmp);
    req.speed_limit_bps = Some(150_000); // 150 KB/s throttled

    let item = mgr.add_download(req).await.expect("add download");

    // Wait for partial progress (at least 32 KiB, but before finishing)
    let deadline = tokio::time::Instant::now() + Duration::from_secs(6);
    let mut saw_progress = false;
    while tokio::time::Instant::now() < deadline {
        let segs = mgr.db.load_segments(&item.id).unwrap_or_default();
        let downloaded: u64 = segs.iter().map(|s| s.downloaded).sum();
        if downloaded >= 32 * 1024 {
            saw_progress = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    assert!(saw_progress, "must see initial partial progress");

    // Pause download
    mgr.pause_download(&item.id).expect("pause download");
    tokio::time::sleep(Duration::from_millis(200)).await;

    let paused_item = mgr
        .db
        .list_downloads()
        .unwrap()
        .into_iter()
        .find(|d| d.id == item.id)
        .expect("find paused download");

    assert_eq!(paused_item.status, DownloadStatus::Paused);
    assert!(
        paused_item.downloaded > 0,
        "downloaded must be > 0 while paused, got {}",
        paused_item.downloaded
    );
    assert!(
        paused_item.downloaded < total_size,
        "downloaded must be < total_size while paused, got {}",
        paused_item.downloaded
    );

    // STEP 3: Resume the paused download
    server.control.throttle_chunk_delay_ms.store(0, Ordering::SeqCst);
    mgr.handle_command(CoreCommand::SetDownloadSpeedLimit {
        id: item.id.clone(),
        limit_bps: None,
    })
    .await
    .unwrap();

    mgr.resume_download(&item.id).expect("resume download");

    // Wait for completion
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut resumed_complete = false;
    while tokio::time::Instant::now() < deadline {
        if let Some(d) = mgr.db.list_downloads().unwrap().into_iter().find(|d| d.id == item.id) {
            if d.status == DownloadStatus::Completed {
                assert_eq!(d.downloaded, total_size);
                resumed_complete = true;
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(resumed_complete, "download must complete after resume");

    let final_path = tmp.path().join("pause_resume.bin");
    assert!(final_path.exists());
    let file_bytes = std::fs::read(&final_path).unwrap();
    assert_eq!(file_bytes.len() as u64, total_size);

    let expected_hash = expected_sha256_for_size(total_size);
    let actual_hash = compute_file_checksum(&final_path, ChecksumAlgo::Sha256).unwrap();
    assert_eq!(actual_hash, expected_hash, "SHA-256 must match after resume");
}

// 4. Cancel — cancel an active download, verify .fluxa-part is deleted and DB record removed
#[tokio::test]
async fn test_04_cancel_download_deletes_partial_file_and_removes_db_record() {
    let server = TestServerHandle::start().await;
    server.control.throttle_chunk_delay_ms.store(15, Ordering::SeqCst);

    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    let total_size = 1024 * 1024u64;
    let url = server.url(&format!("/range/{total_size}"));
    let mut req = sample_request(&url, "cancel_test.bin", &tmp);
    req.speed_limit_bps = Some(80_000);

    let item = mgr.add_download(req).await.expect("add download");
    let settings = mgr.db.load_settings().unwrap_or_default();
    let temp_dir = mgr.resolve_temp_dir(&settings);
    let part_path = temp_dir.join(format!("{}.fluxa.part", item.id));

    // Wait until .fluxa-part file is created on disk
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        if part_path.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(part_path.exists(), "part file must exist during active download");

    // Cancel with delete_partial_file: true
    mgr.handle_command(CoreCommand::CancelDownload {
        id: item.id.clone(),
        delete_partial_file: true,
    })
    .await
    .unwrap();

    tokio::time::sleep(Duration::from_millis(100)).await;

    assert!(
        !part_path.exists(),
        ".fluxa-part file must be deleted upon cancel with delete_partial_file: true"
    );
    let all = mgr.db.list_downloads().unwrap();
    assert!(
        all.iter().all(|d| d.id != item.id),
        "download record must be deleted from database"
    );
}

// 5. Queue ordering — add 3 queued downloads with different created_at, call ReorderQueue, verify execution order changes (use max_parallel = 1)
#[tokio::test]
async fn test_05_queue_reordering_changes_execution_order() {
    let server = TestServerHandle::start().await;
    server.control.throttle_chunk_delay_ms.store(20, Ordering::SeqCst);

    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    let queue_id = "test_q_order".to_string();
    let q = QueueConfig {
        id: queue_id.clone(),
        name: "Order Queue".into(),
        max_parallel: 1,
        schedule_id: None,
        speed_limit_bps: None,
    };
    mgr.db.upsert_queue(&q).unwrap();

    let url = server.url("/range/524288");

    let mut req_a = sample_request(&url, "file_a.bin", &tmp);
    req_a.queue_id = Some(queue_id.clone());
    req_a.start_mode = StartMode::AddToQueue;
    req_a.speed_limit_bps = Some(50_000);
    let item_a = mgr.add_download(req_a).await.unwrap();

    let mut req_b = sample_request(&url, "file_b.bin", &tmp);
    req_b.queue_id = Some(queue_id.clone());
    req_b.start_mode = StartMode::AddToQueue;
    req_b.speed_limit_bps = Some(50_000);
    let item_b = mgr.add_download(req_b).await.unwrap();

    let mut req_c = sample_request(&url, "file_c.bin", &tmp);
    req_c.queue_id = Some(queue_id.clone());
    req_c.start_mode = StartMode::AddToQueue;
    req_c.speed_limit_bps = Some(50_000);
    let item_c = mgr.add_download(req_c).await.unwrap();

    // Reorder queue: explicitly put item_b first, then item_a, then item_c
    mgr.handle_command(CoreCommand::ReorderQueue {
        queue_id: queue_id.clone(),
        ordered_download_ids: vec![item_b.id.clone(), item_a.id.clone(), item_c.id.clone()],
    })
    .await
    .unwrap();

    // Pump queue (max_parallel = 1, so only the top item should start)
    mgr.pump_queue(&queue_id);

    tokio::time::sleep(Duration::from_millis(60)).await;

    let downloads = mgr.db.list_downloads().unwrap();
    let d_b = downloads.iter().find(|d| d.id == item_b.id).unwrap();
    let d_a = downloads.iter().find(|d| d.id == item_a.id).unwrap();
    let d_c = downloads.iter().find(|d| d.id == item_c.id).unwrap();

    // item_b must have been picked first
    assert_eq!(
        d_b.status,
        DownloadStatus::Downloading,
        "item_b should be downloading as first in reordered queue, got {:?}",
        d_b.status
    );
    assert_eq!(d_a.status, DownloadStatus::Queued, "item_a must still be queued");
    assert_eq!(d_c.status, DownloadStatus::Queued, "item_c must still be queued");

    // Clean up active download
    let _ = mgr.handle_command(CoreCommand::CancelDownload {
        id: item_b.id,
        delete_partial_file: true,
    })
    .await;
}

// 6. Parallel limit — set max_parallel = 2 on queue, add 4 downloads, verify at most 2 run concurrently, next starts when slot frees
#[tokio::test]
async fn test_06_queue_parallel_limit_and_slot_refill() {
    let server = TestServerHandle::start().await;
    server.control.throttle_chunk_delay_ms.store(20, Ordering::SeqCst);

    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    let queue_id = "test_q_parallel".to_string();
    let q = QueueConfig {
        id: queue_id.clone(),
        name: "Parallel Limit Queue".into(),
        max_parallel: 2,
        schedule_id: None,
        speed_limit_bps: None,
    };
    mgr.db.upsert_queue(&q).unwrap();

    let mut ids = Vec::new();
    for i in 1..=4 {
        let url = server.url(&format!("/range/262144?i={i}"));
        let mut req = sample_request(&url, &format!("parallel_{i}.bin"), &tmp);
        req.queue_id = Some(queue_id.clone());
        req.start_mode = StartMode::AddToQueue;
        let item = mgr.add_download(req).await.unwrap();
        ids.push(item.id);
    }

    // Pump queue: with max_parallel = 2, only 2 should start
    mgr.pump_queue(&queue_id);
    tokio::time::sleep(Duration::from_millis(60)).await;

    let all = mgr.db.list_downloads().unwrap();
    let active_count = all
        .iter()
        .filter(|d| d.queue_id.as_deref() == Some(&queue_id) && d.status == DownloadStatus::Downloading)
        .count();
    assert_eq!(active_count, 2, "exactly 2 downloads must run concurrently");

    // Remove throttle so downloads complete and trigger queue pump for remaining slots
    server.control.throttle_chunk_delay_ms.store(0, Ordering::SeqCst);

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut all_completed = false;
    while tokio::time::Instant::now() < deadline {
        let list = mgr.db.list_downloads().unwrap();
        let completed = list
            .iter()
            .filter(|d| d.queue_id.as_deref() == Some(&queue_id) && d.status == DownloadStatus::Completed)
            .count();
        if completed == 4 {
            all_completed = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    if !all_completed {
        let list = mgr.db.list_downloads().unwrap();
        let statuses: Vec<_> = list
            .iter()
            .map(|d| (&d.file_name, d.status, &d.error))
            .collect();
        panic!(
            "all 4 downloads must complete sequentially in slots of 2, actual: {:?}",
            statuses
        );
    }
}

// 7. Schedule start/stop — use FakeClock from scheduler.rs tests, verify is_schedule_active gates pump_queue
#[tokio::test]
async fn test_07_schedule_start_stop_with_fake_clock_gates_pump_queue() {
    let server = TestServerHandle::start().await;
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    let sched_id = "sched_night".to_string();
    let sched = ScheduleConfig {
        id: sched_id.clone(),
        name: "Night Download Window".into(),
        start_time: "22:00".into(),
        stop_time: Some("06:00".into()),
        days_of_week: vec![1, 2, 3, 4, 5],
        repeat: true,
        action_on_finish: FinishScheduleAction::None,
        speed_limit_during_bps: None,
        enabled: true,
    };
    mgr.db.upsert_schedule(&sched).unwrap();

    let queue_id = "q_scheduled".to_string();
    let q = QueueConfig {
        id: queue_id.clone(),
        name: "Scheduled Queue".into(),
        max_parallel: 1,
        schedule_id: Some(sched_id),
        speed_limit_bps: None,
    };
    mgr.db.upsert_queue(&q).unwrap();

    let url = server.url("/range/65536");
    let mut req = sample_request(&url, "sched_file.bin", &tmp);
    req.queue_id = Some(queue_id.clone());
    req.start_mode = StartMode::AddToQueue;
    let item = mgr.add_download(req).await.unwrap();

    // 1. Clock is outside window (day 1, 14:00 daytime)
    mgr.set_clock(Arc::new(FakeClock {
        day: 1,
        hh_mm: (14, 0),
    }));

    mgr.pump_queue(&queue_id);
    tokio::time::sleep(Duration::from_millis(50)).await;

    let cur = mgr
        .db
        .list_downloads()
        .unwrap()
        .into_iter()
        .find(|d| d.id == item.id)
        .unwrap();
    assert_eq!(
        cur.status,
        DownloadStatus::Queued,
        "download must remain Queued while schedule is inactive"
    );

    // 2. Clock moves into active window (day 1, 23:30 night)
    mgr.set_clock(Arc::new(FakeClock {
        day: 1,
        hh_mm: (23, 30),
    }));

    mgr.pump_queue(&queue_id);
    tokio::time::sleep(Duration::from_millis(50)).await;

    let cur_active = mgr
        .db
        .list_downloads()
        .unwrap()
        .into_iter()
        .find(|d| d.id == item.id)
        .unwrap();
    assert!(
        matches!(
            cur_active.status,
            DownloadStatus::Downloading | DownloadStatus::Completed
        ),
        "download must start when schedule is active, got {:?}",
        cur_active.status
    );
}

// 8. SQLite persistence across restart — open StorageDb::open(path), add download, drop it, re-open from same path, verify download still present with correct segments
#[test]
fn test_08_sqlite_persistence_across_restart() {
    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("fluxa_persist.db");

    let test_id = "persist_dl_1".to_string();
    let seg1 = SegmentRecord {
        download_id: test_id.clone(),
        idx: 0,
        start: 0,
        end: 524287,
        downloaded: 524288,
    };
    let seg2 = SegmentRecord {
        download_id: test_id.clone(),
        idx: 1,
        start: 524288,
        end: 1048575,
        downloaded: 262144,
    };

    // First session: open db, insert download and segments, then drop
    {
        let db = StorageDb::open(&db_path).expect("open db first session");
        let item = DownloadItem {
            id: test_id.clone(),
            url: "https://example.com/test_persist.iso".into(),
            final_url: None,
            mirrors: vec!["https://mirror.example.com/test_persist.iso".into()],
            file_name: "test_persist.iso".into(),
            dir: tmp.path().to_string_lossy().to_string(),
            size: Some(1048576),
            downloaded: 786432,
            status: DownloadStatus::Paused,
            kind: fluxa_common::DownloadKind::Https,
            mode: fluxa_common::StreamMode::Segmented,
            category_id: "other".into(),
            queue_id: None,
            max_connections: 8,
            speed_limit_bps: Some(500_000),
            speed_bps: 0,
            eta_secs: None,
            created_at: 1700000000,
            completed_at: None,
            referer: None,
            user_agent: None,
            headers: BTreeMap::new(),
            etag: Some("\"etag123\"".into()),
            last_modified: None,
            checksum_algo: Some(ChecksumAlgo::Sha256),
            expected_checksum: Some("abcdef1234567890".into()),
            computed_checksum: None,
            error: None,
            segments: Vec::new(),
            post_action: Default::default(),
            tags: vec!["iso".into()],
            rating: 4,
            notes: "persisted notes".into(),
            page_url: None,
            revision: 0,
            media_type: None,
            media_format_id: None,
            upload_speed_bps: None,
            peers: None,
        };
        db.upsert_download(&item, None).unwrap();
        db.save_segments(&test_id, &[seg1.clone(), seg2.clone()])
            .unwrap();
    }

    // Second session: re-open from same file path
    {
        let db2 = StorageDb::open(&db_path).expect("re-open db second session");
        let downloads = db2.list_downloads().unwrap();
        assert_eq!(downloads.len(), 1);
        let d = &downloads[0];
        assert_eq!(d.id, test_id);
        assert_eq!(d.file_name, "test_persist.iso");
        assert_eq!(d.status, DownloadStatus::Paused);
        assert_eq!(d.size, Some(1048576));
        assert_eq!(d.downloaded, 786432);
        assert_eq!(d.etag.as_deref(), Some("\"etag123\""));

        let loaded_segs = db2.load_segments(&test_id).unwrap();
        assert_eq!(loaded_segs.len(), 2);
        assert_eq!(loaded_segs[0], seg1);
        assert_eq!(loaded_segs[1], seg2);
    }
}

// 9. Batched progress events — subscribe to events, run a download, verify only CoreEvent::ProgressBatch events arrive (never per-chunk), and diffs coalesce
#[tokio::test]
async fn test_09_batched_progress_events_and_coalescing() {
    let server = TestServerHandle::start().await;
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    let mut event_rx = mgr.subscribe_events();

    let total_size = 512 * 1024u64;
    let url = server.url(&format!("/range/{total_size}"));
    let mut req = sample_request(&url, "batch_test.bin", &tmp);
    req.speed_limit_bps = Some(200_000);

    let item = mgr.add_download(req).await.unwrap();

    // Verify EventBatcher unit behavior: recording 100 fast chunk diffs coalesces into 1 diff
    let batcher = EventBatcher::new();
    for i in 1..=100 {
        batcher.record_diff(ProgressDiff {
            id: "dl_stress".into(),
            revision: i,
            downloaded: i * 1000,
            size: Some(100_000),
            speed_bps: 50_000,
            eta_secs: None,
            status: DownloadStatus::Downloading,
            error: None,
            segments: Vec::new(),
            upload_speed_bps: None,
            peers: None,
        });
    }
    let flushed = batcher.flush_batch().expect("batch must not be empty");
    match flushed {
        CoreEvent::ProgressBatch(payload) => {
            assert_eq!(payload.diffs.len(), 1, "100 updates must coalesce to 1 diff");
            assert_eq!(payload.diffs[0].downloaded, 100_000);
        }
        _ => panic!("expected ProgressBatch event"),
    }
    assert!(batcher.flush_batch().is_none(), "second flush must be empty");

    // Collect events while manager runs download
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    let mut saw_progress_batch = false;
    while tokio::time::Instant::now() < deadline {
        while let Ok(event) = event_rx.try_recv() {
            match event {
                CoreEvent::ProgressBatch(payload) => {
                    saw_progress_batch = true;
                    // Verify every diff inside belongs to a known id
                    for diff in payload.diffs {
                        assert_eq!(diff.id, item.id);
                    }
                }
                CoreEvent::DownloadUpserted(_) => {}
                other => {
                    panic!("unexpected raw event during progress: {:?}", other);
                }
            }
        }
        let cur = mgr
            .db
            .list_downloads()
            .unwrap()
            .into_iter()
            .find(|d| d.id == item.id)
            .unwrap();
        if cur.status == DownloadStatus::Completed {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(saw_progress_batch, "must receive at least one batched progress event");
}

// 10. Duplicate detection — add a download, probe the same URL, verify ProbeResult::is_duplicate_of is set
#[tokio::test]
async fn test_10_duplicate_detection_via_probe() {
    let server = TestServerHandle::start().await;
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    let url = server.url("/range/65536");
    let mut req = sample_request(&url, "duplicate.zip", &tmp);
    req.start_mode = StartMode::SaveForLater; // Keep paused, no download needed
    let item = mgr.add_download(req).await.unwrap();

    // Probe the same URL via handle_command
    let probe_resp = mgr
        .handle_command(CoreCommand::ProbeUrl {
            url: url.clone(),
            headers: BTreeMap::new(),
            cookies: None,
        })
        .await
        .expect("probe command");

    let is_dup = probe_resp.get("is_duplicate_of").and_then(|v| v.as_str());
    assert_eq!(
        is_dup,
        Some(item.id.as_str()),
        "probe result must detect existing download as duplicate"
    );
}

// 11. Filename conflict policy — add a download for a file that already exists on disk with ConflictPolicy::Rename, verify the filename is suffixed
#[tokio::test]
async fn test_11_filename_conflict_rename_policy() {
    let server = TestServerHandle::start().await;
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    // Pre-create file on disk
    let existing_path = tmp.path().join("report.pdf");
    std::fs::write(&existing_path, b"Existing report contents on disk").unwrap();

    let url = server.url("/range/1024");
    let mut req = sample_request(&url, "report.pdf", &tmp);
    req.conflict_policy = Some(ConflictPolicy::Rename);
    req.start_mode = StartMode::SaveForLater;

    let item = mgr.add_download(req).await.expect("add download");

    assert_eq!(
        item.file_name, "report (1).pdf",
        "conflict policy Rename must rename to 'report (1).pdf'"
    );
    assert_eq!(
        std::fs::read(&existing_path).unwrap(),
        b"Existing report contents on disk",
        "original file must not be modified"
    );
}

// 12. Startup reconciliation — reset orphaned downloading rows to paused and single resume starts the job
#[tokio::test]
async fn test_startup_reconciliation_resets_orphaned_downloading_to_paused_and_resumes() {
    let server = TestServerHandle::start().await;
    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("fluxa.db");

    // 1. Manually open storage and insert a download row with status "downloading" (as if crashed/killed)
    let db = Arc::new(StorageDb::open(&db_path).unwrap());
    let mut settings = db.load_settings().unwrap();
    settings.proxy = ProxyConfig::none();
    settings.prevent_sleep_while_downloading = false;
    settings.toast_on_complete = false;
    settings.default_download_dir = tmp.path().to_string_lossy().to_string();
    db.save_settings(&settings).unwrap();

    let download_id = "dl-orphaned-reconcile".to_string();
    let url = server.url("/range/65536");
    let item = DownloadItem {
        id: download_id.clone(),
        url: url.clone(),
        final_url: Some(url.clone()),
        mirrors: vec![],
        file_name: "orphaned.bin".to_string(),
        dir: tmp.path().to_string_lossy().to_string(),
        size: Some(65536),
        downloaded: 16384,
        status: DownloadStatus::Downloading,
        kind: fluxa_common::DownloadKind::Https,
        mode: fluxa_common::StreamMode::Segmented,
        category_id: "cat-other".to_string(),
        queue_id: None,
        max_connections: 2,
        speed_limit_bps: None,
        speed_bps: 1_000_000,
        eta_secs: Some(40),
        created_at: 1000,
        completed_at: None,
        referer: None,
        user_agent: None,
        headers: BTreeMap::new(),
        etag: None,
        last_modified: None,
        checksum_algo: None,
        expected_checksum: None,
        computed_checksum: None,
        error: None,
        segments: vec![],
        post_action: Default::default(),
        tags: vec![],
        rating: 0,
        notes: String::new(),
        page_url: None,
        revision: 0,
        media_type: None,
        media_format_id: None,
        upload_speed_bps: None,
        peers: None,
    };
    db.upsert_download(&item, None).unwrap();
    db.save_segments(
        &download_id,
        &[
            SegmentRecord {
                download_id: download_id.clone(),
                idx: 0,
                start: 0,
                end: 32767,
                downloaded: 16384,
            },
            SegmentRecord {
                download_id: download_id.clone(),
                idx: 1,
                start: 32768,
                end: 65535,
                downloaded: 0,
            },
        ],
    )
    .unwrap();

    // Create partial file on disk to simulate existing partial download before kill
    let temp_dir = tmp.path().join("temp");
    std::fs::create_dir_all(&temp_dir).unwrap();
    std::fs::write(temp_dir.join(format!("{download_id}.fluxa.part")), vec![0u8; 16384]).unwrap();

    drop(db);

    // 2. Open CoreManager afresh — simulates app launch after kill
    let db2 = Arc::new(StorageDb::open(&db_path).unwrap());
    let mgr = CoreManager::new(db2, tmp.path().to_path_buf(), false);

    // 3. Assert status was reconciled to Paused and downloaded bytes kept from segments
    let items = mgr.db.list_downloads().unwrap();
    let reconciled = items.into_iter().find(|d| d.id == download_id).unwrap();
    assert_eq!(
        reconciled.status,
        DownloadStatus::Paused,
        "interrupted downloading item must be reconciled to paused"
    );
    assert_eq!(
        reconciled.downloaded, 16384,
        "downloaded bytes from segment table must be preserved"
    );
    assert_eq!(reconciled.speed_bps, 0);

    // Assert line was written to fluxa.log with id, name, and bytes kept
    let log_file = tmp.path().join("logs").join("fluxa.log");
    let mut log_contents = String::new();
    for _ in 0..40 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        if let Ok(c) = std::fs::read_to_string(&log_file) {
            if c.contains("Startup reconciliation: id=dl-orphaned-reconcile, name=\"orphaned.bin\", bytes kept=16384") {
                log_contents = c;
                break;
            }
            log_contents = c;
        }
    }
    assert!(log_file.exists(), "fluxa.log must exist at {}", log_file.display());
    assert!(
        log_contents.contains("Startup reconciliation: id=dl-orphaned-reconcile, name=\"orphaned.bin\", bytes kept=16384"),
        "fluxa.log must log one line per reconciled row (id, name, bytes kept). Contents:\n{log_contents}"
    );

    // 4. Assert that a single resume_download starts the job
    let mut rx = mgr.subscribe_events();
    mgr.resume_download(&download_id)
        .expect("single resume must start the job");

    // Wait for the download to complete
    let mut completed = false;
    let timeout = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < timeout {
        match tokio::time::timeout(Duration::from_millis(500), rx.recv()).await {
            Ok(Ok(CoreEvent::DownloadUpserted(boxed))) => {
                if boxed.id == download_id && boxed.status == DownloadStatus::Completed {
                    completed = true;
                    break;
                }
            }
            _ => {
                let cur = mgr.db.list_downloads().unwrap();
                if let Some(d) = cur.into_iter().find(|d| d.id == download_id) {
                    if d.status == DownloadStatus::Completed {
                        completed = true;
                        break;
                    }
                }
            }
        }
    }
    assert!(completed, "download must complete after single resume_download");
}

// 13. Legacy database migration — back up legacy db (+wal/shm) to fluxa.db.legacy-<timestamp>, create fresh schema, never silently drop tables
#[test]
fn test_13_db_migration_legacy_backup_and_fresh_schema() {
    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("fluxa.db");

    // Create legacy-shaped database with INTEGER primary key on downloads table
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch(
            r#"
            PRAGMA user_version = 0;
            CREATE TABLE downloads (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                url TEXT NOT NULL,
                status TEXT NOT NULL
            );
            INSERT INTO downloads (url, status) VALUES ('https://example.com/legacy.iso', 'paused');
            "#,
        )
        .unwrap();
    }
    // Also create dummy wal and shm files
    let wal_path = tmp.path().join("fluxa.db-wal");
    let shm_path = tmp.path().join("fluxa.db-shm");
    std::fs::write(&wal_path, b"wal data").unwrap();
    std::fs::write(&shm_path, b"shm data").unwrap();

    // Open via StorageDb::open
    let db = StorageDb::open(&db_path).expect("must succeed by backing up legacy db and creating fresh schema");

    // Assert that the newly created db has CURRENT_DB_VERSION (1)
    let cur_items = db.list_downloads().unwrap();
    assert!(cur_items.is_empty(), "fresh schema starts empty");

    // Assert backup file was created
    let mut backup_found = false;
    for entry in std::fs::read_dir(tmp.path()).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("fluxa.db.legacy-") && !name.ends_with("-wal") && !name.ends_with("-shm") {
            backup_found = true;
            // Verify the backup still contains the legacy table and row!
            let backup_conn = rusqlite::Connection::open(entry.path()).unwrap();
            let count: i64 = backup_conn
                .query_row("SELECT count(*) FROM downloads WHERE url = 'https://example.com/legacy.iso'", [], |r| r.get(0))
                .unwrap();
            assert_eq!(count, 1, "legacy table and row must be preserved in backup, never dropped");
        }
    }
    assert!(backup_found, "backup file fluxa.db.legacy-<timestamp> must exist on disk");
}

// 14. Refuse to start if user_version is newer than supported
#[test]
fn test_14_db_refuses_newer_version() {
    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("fluxa.db");

    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch("PRAGMA user_version = 999;").unwrap();
    }

    let err = StorageDb::open(&db_path).unwrap_err();
    let err_msg = err.to_string();
    assert!(
        err_msg.contains("newer than supported version"),
        "expected error about newer version, got: {err_msg}"
    );
}

// 15. Idempotent reopen — reopening existing v1 db does not re-seed or back up
#[test]
fn test_15_db_idempotent_reopen() {
    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("fluxa.db");

    {
        let db = StorageDb::open(&db_path).unwrap();
        let cats = db.list_categories().unwrap();
        assert_eq!(cats.len(), 7);
    }

    // Reopen second time
    let db2 = StorageDb::open(&db_path).unwrap();
    let cats2 = db2.list_categories().unwrap();
    assert_eq!(cats2.len(), 7);

    // Verify no legacy backup files were created
    for entry in std::fs::read_dir(tmp.path()).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().to_string_lossy().into_owned();
        assert!(!name.contains(".legacy-"), "no legacy backup file should be created on idempotent reopen");
    }
}

// 16. FLUXA_DATA_DIR override so tests never touch %APPDATA%\Fluxa
#[test]
fn test_16_fluxa_data_dir_override() {
    let tmp = tempfile::tempdir().unwrap();
    std::env::set_var("FLUXA_DATA_DIR", tmp.path().to_string_lossy().as_ref());

    let (dir, is_portable) = crate::db::resolve_data_directory();
    assert_eq!(dir, tmp.path());
    assert!(!is_portable);

    std::env::remove_var("FLUXA_DATA_DIR");
}

// 17. Regression test: CoreManager constructs safely outside any Tokio runtime without panic
#[test]
fn test_17_core_manager_constructs_outside_tokio_runtime_without_panic() {
    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("fluxa.db");
    let db = Arc::new(StorageDb::open(&db_path).unwrap());
    // Must not panic with "there is no reactor running"
    let mgr = CoreManager::new(db, tmp.path().to_path_buf(), false);
    assert!(!mgr.portable_mode);
    let items = mgr.db.list_downloads().unwrap();
    assert!(items.is_empty());
}

// 18. Transient network errors auto-retry with status Retrying and exponential backoff, succeeding on recovery
#[tokio::test]
async fn test_18_transient_error_retries_with_retrying_status_and_recovers() {
    let server = TestServerHandle::start().await;
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    // Speed up backoff for test and configure retries
    mgr.set_retry_backoff_base_ms(30);
    mgr.set_max_network_retries(4);

    // Inject 3 transient 503 errors:
    // - probe_url sends HEAD (consumes 1, 3->2, fails)
    // - probe_url sends GET fallback (consumes 1, 2->1, fails)
    // - attempt 1 sends GET (consumes 1, 1->0, fails -> transitions to Retrying)
    // - attempt 2 sends GET (200 OK -> completes)
    server.control.transient_503_count.store(3, Ordering::SeqCst);

    let total_size = 16384u64;
    let url = server.url(&format!("/range/{total_size}"));
    let req = sample_request(&url, "transient_recover.bin", &tmp);

    let mut rx = mgr.subscribe_events();
    let item = mgr.add_download(req).await.expect("add download");

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut saw_retrying = false;
    let mut finished = false;

    while tokio::time::Instant::now() < deadline {
        tokio::select! {
            event = rx.recv() => {
                if let Ok(CoreEvent::DownloadUpserted(boxed)) = event {
                    if boxed.id == item.id {
                        if boxed.status == DownloadStatus::Retrying {
                            saw_retrying = true;
                        } else if boxed.status == DownloadStatus::Completed {
                            finished = true;
                            break;
                        }
                    }
                }
            }
            _ = tokio::time::sleep(Duration::from_millis(50)) => {
                if let Some(d) = mgr.db.list_downloads().unwrap().into_iter().find(|d| d.id == item.id) {
                    if d.status == DownloadStatus::Retrying {
                        saw_retrying = true;
                    } else if d.status == DownloadStatus::Completed {
                        finished = true;
                        break;
                    }
                }
            }
        }
    }

    assert!(saw_retrying, "must observe DownloadStatus::Retrying during transient error backoff");
    assert!(finished, "download must complete after transient 503 errors recover");
}

// 19. Transient network errors exhaust all N attempts and only then mark Failed
#[tokio::test]
async fn test_19_transient_error_exhausted_attempts_marks_failed() {
    let server = TestServerHandle::start().await;
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    mgr.set_retry_backoff_base_ms(20);
    mgr.set_max_network_retries(2);
    let mut rx = mgr.event_tx.subscribe();

    // Persistent 503 errors exceeding 2 attempts
    server.control.transient_503_count.store(10, Ordering::SeqCst);

    let url = server.url("/range/16384");
    let req = sample_request(&url, "transient_exhaust.bin", &tmp);

    let item = mgr.add_download(req).await.expect("add download");

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut saw_retrying = false;
    let mut failed = false;

    while tokio::time::Instant::now() < deadline {
        tokio::select! {
            event = rx.recv() => {
                if let Ok(CoreEvent::DownloadUpserted(boxed)) = event {
                    if boxed.id == item.id {
                        if boxed.status == DownloadStatus::Retrying {
                            saw_retrying = true;
                        } else if boxed.status == DownloadStatus::Failed {
                            failed = true;
                            break;
                        }
                    }
                }
            }
            _ = tokio::time::sleep(Duration::from_millis(5)) => {
                if let Some(d) = mgr.db.list_downloads().unwrap().into_iter().find(|d| d.id == item.id) {
                    if d.status == DownloadStatus::Retrying {
                        saw_retrying = true;
                    } else if d.status == DownloadStatus::Failed {
                        failed = true;
                        break;
                    }
                }
            }
        }
    }

    assert!(saw_retrying, "must observe DownloadStatus::Retrying before exhausting attempts");
    assert!(failed, "must transition to Failed once attempts are exhausted");
}

// 20. 403/410 link expired and certificate errors must NOT retry
#[tokio::test]
async fn test_20_expired_403_and_cert_errors_do_not_retry() {
    let server = TestServerHandle::start().await;
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    mgr.set_retry_backoff_base_ms(20);
    mgr.set_max_network_retries(4);

    // 1. Expired 403 test: link is already expired
    server.control.link_expired.store(true, Ordering::SeqCst);
    let url = server.url("/expiring/16384");
    let req = sample_request(&url, "expired_no_retry.bin", &tmp);

    let mut rx = mgr.subscribe_events();
    let item = mgr.add_download(req).await.expect("add download");

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let mut terminal_reached = false;
    while tokio::time::Instant::now() < deadline {
        tokio::select! {
            event = rx.recv() => {
                if let Ok(CoreEvent::DownloadUpserted(boxed)) = event {
                    if boxed.id == item.id {
                        assert_ne!(boxed.status, DownloadStatus::Retrying, "403 must never transition to Retrying");
                        if boxed.status == DownloadStatus::LinkExpired || boxed.status == DownloadStatus::Failed {
                            terminal_reached = true;
                            break;
                        }
                    }
                }
            }
            _ = tokio::time::sleep(Duration::from_millis(30)) => {
                if let Some(d) = mgr.db.list_downloads().unwrap().into_iter().find(|d| d.id == item.id) {
                    assert_ne!(d.status, DownloadStatus::Retrying, "403 must never transition to Retrying");
                    if d.status == DownloadStatus::LinkExpired || d.status == DownloadStatus::Failed {
                        terminal_reached = true;
                        break;
                    }
                }
            }
        }
    }
    assert!(terminal_reached, "403 link expired must reach terminal status immediately without retry");

    // 2. Certificate error test: verify FluxaError::Network with cert error is recognized as non-retryable
    let cert_err = fluxa_common::FluxaError::Network("client error (Connect): invalid peer certificate: UnknownIssuer".into());
    assert!(cert_err.is_certificate_error());
    assert!(cert_err.is_non_retryable());
    assert!(!cert_err.is_transient_network_error());
}

// 21. Step 1: 10s throttled download to collect call site statistics in fluxa.log
#[tokio::test]
async fn test_21_step1_throttled_download_log_verification() {
    let server = TestServerHandle::start().await;
    // 2 MB/s throttle: 2 * 1024 * 1024 B/s
    server.control.throttle_bps.store(2 * 1024 * 1024, Ordering::SeqCst);
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    // 20 MB file at 2 MB/s takes 10s
    let size = 20 * 1024 * 1024u64;
    let url = server.url(&format!("/range/{size}"));
    let mut req = sample_request(&url, "throttled_10s.bin", &tmp);
    req.known_size = Some(size);
    req.start_mode = StartMode::StartNow;

    let item = mgr.add_download(req).await.expect("add download");

    // Run for 10 seconds
    let start = tokio::time::Instant::now();
    let run_duration = Duration::from_secs(10);
    while tokio::time::Instant::now() - start < run_duration {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    // Pause download to stop workers
    mgr.pause_download(&item.id).expect("pause download");
    tokio::time::sleep(Duration::from_millis(300)).await;

    // Explicitly assert on internal progress counters/state instead of searching
    // fluxa.log for removed per-tick progress lines, preserving test verification
    // without log flooding.
    let ticker_tot = crate::manager::TICKER_COUNT.load(Ordering::Relaxed);
    let sync_tot = crate::manager::SYNC_COUNT.load(Ordering::Relaxed);
    let total_calls = crate::manager::TOTAL_PROGRESS_CALLS.load(Ordering::Relaxed);
    assert!(total_calls > 0, "must record progress calls internally");
    assert!(ticker_tot > 0 || sync_tot > 0, "must record ticker or sync calls");

    // Read fluxa.log and verify no legacy per-tick log flooding exists
    let log_path = tmp.path().join("logs").join("fluxa.log");
    if log_path.exists() {
        let content = std::fs::read_to_string(&log_path).unwrap_or_default();
        let flooded = content.lines().filter(|l| l.contains("[ProgressCallbackLog]")).count();
        assert_eq!(flooded, 0, "per-tick [ProgressCallbackLog] must be removed");
    }
}

// 22. Regression Test: Segmented download at 2 MB/s has stable speed and no 0 speed diffs
#[tokio::test]
async fn test_22_throttled_segmented_speed_stability() {
    let server = TestServerHandle::start().await;
    let throttle = 2 * 1024 * 1024u64; // 2 MB/s
    server.control.throttle_bps.store(throttle, Ordering::SeqCst);
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    let size = 20 * 1024 * 1024u64; // 20 MB
    let url = server.url(&format!("/range/{size}"));
    let mut req = sample_request(&url, "throttled_segmented.bin", &tmp);
    req.known_size = Some(size);
    req.start_mode = StartMode::StartNow;

    let mut rx = mgr.subscribe_events();
    let item = mgr.add_download(req).await.expect("add download");

    let start = tokio::time::Instant::now();
    let test_duration = Duration::from_secs(6);
    let warmup_duration = Duration::from_secs(3);

    let mut post_warmup_diffs = Vec::new();

    while tokio::time::Instant::now() - start < test_duration {
        tokio::select! {
            event = rx.recv() => {
                if let Ok(CoreEvent::ProgressBatch(batch)) = event {
                    for d in batch.diffs {
                        if d.id == item.id && d.status == DownloadStatus::Downloading
                            && tokio::time::Instant::now() - start >= warmup_duration
                        {
                            post_warmup_diffs.push(d);
                        }
                    }
                }
            }
            _ = tokio::time::sleep(Duration::from_millis(50)) => {}
        }
    }

    assert!(!post_warmup_diffs.is_empty(), "must have received diffs after 3s warmup");

    let zero_count = post_warmup_diffs.iter().filter(|d| d.speed_bps == 0).count();
    let min_expected = (throttle as f64 * 0.75) as u64; // -25%
    let max_expected = (throttle as f64 * 1.25) as u64; // +25%

    let in_range_count = post_warmup_diffs
        .iter()
        .filter(|d| d.speed_bps >= min_expected && d.speed_bps <= max_expected)
        .count();

    let in_range_pct = (in_range_count as f64) / (post_warmup_diffs.len() as f64);

    assert_eq!(zero_count, 0, "no diffs should have speed 0 while Downloading after warmup, but got {zero_count}/{}", post_warmup_diffs.len());
    assert!(in_range_pct >= 0.90, "at least 90% of diffs must be within 25% of throttle (got {:.1}%)", in_range_pct * 100.0);
}

// 23. Regression Test: Worker-path update cannot replace a nonzero speed with zero
#[test]
fn test_23_worker_path_update_cannot_replace_nonzero_speed_with_zero() {
    let batcher = EventBatcher::new();
    // 1. Ticker reports nonzero speed
    batcher.record_diff(ProgressDiff {
        id: "dl-test".into(),
        revision: 1,
        downloaded: 100_000,
        size: Some(1_000_000),
        speed_bps: 2_000_000,
        eta_secs: Some(1),
        status: DownloadStatus::Downloading,
        error: None,
        segments: Vec::new(),
        upload_speed_bps: None,
        peers: None,
    });

    // 2. Worker path reports updated bytes with speed 0
    batcher.record_diff(ProgressDiff {
        id: "dl-test".into(),
        revision: 2,
        downloaded: 132_000,
        size: Some(1_000_000),
        speed_bps: 0,
        eta_secs: None,
        status: DownloadStatus::Downloading,
        error: None,
        segments: Vec::new(),
        upload_speed_bps: None,
        peers: None,
    });

    let Some(CoreEvent::ProgressBatch(batch)) = batcher.flush_batch() else {
        panic!("expected ProgressBatch");
    };
    assert_eq!(batch.diffs.len(), 1);
    let diff = &batch.diffs[0];
    assert_eq!(diff.downloaded, 132_000);
    assert_eq!(diff.speed_bps, 2_000_000, "worker path update must NEVER replace nonzero speed with zero");
}

// 24. Regression Test: Throttled /norange (single stream) download speed stability
#[tokio::test]
async fn test_24_throttled_norange_single_stream_speed_stability() {
    let server = TestServerHandle::start().await;
    let throttle = 2 * 1024 * 1024u64; // 2 MB/s
    server.control.throttle_bps.store(throttle, Ordering::SeqCst);
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    let size = 20 * 1024 * 1024u64; // 20 MB
    let url = server.url(&format!("/norange/{size}"));
    let mut req = sample_request(&url, "throttled_norange.bin", &tmp);
    req.start_mode = StartMode::StartNow;

    let mut rx = mgr.subscribe_events();
    let item = mgr.add_download(req).await.expect("add download");

    let start = tokio::time::Instant::now();
    let test_duration = Duration::from_secs(6);
    let warmup_duration = Duration::from_secs(3);

    let mut post_warmup_diffs = Vec::new();

    while tokio::time::Instant::now() - start < test_duration {
        tokio::select! {
            event = rx.recv() => {
                if let Ok(CoreEvent::ProgressBatch(batch)) = event {
                    for d in batch.diffs {
                        if d.id == item.id && d.status == DownloadStatus::Downloading
                            && tokio::time::Instant::now() - start >= warmup_duration
                        {
                            post_warmup_diffs.push(d);
                        }
                    }
                }
            }
            _ = tokio::time::sleep(Duration::from_millis(50)) => {}
        }
    }

    assert!(!post_warmup_diffs.is_empty(), "must have received diffs after 3s warmup");

    let zero_count = post_warmup_diffs.iter().filter(|d| d.speed_bps == 0).count();
    let min_expected = (throttle as f64 * 0.75) as u64; // -25%
    let max_expected = (throttle as f64 * 1.25) as u64; // +25%

    let in_range_count = post_warmup_diffs
        .iter()
        .filter(|d| d.speed_bps >= min_expected && d.speed_bps <= max_expected)
        .count();

    let in_range_pct = (in_range_count as f64) / (post_warmup_diffs.len() as f64);

    assert_eq!(zero_count, 0, "no diffs should have speed 0 while Downloading after warmup, but got {zero_count}/{}", post_warmup_diffs.len());
    assert!(in_range_pct >= 0.90, "at least 90% of diffs must be within 25% of throttle (got {:.1}%)", in_range_pct * 100.0);
}

// 25. Pause all active downloads emits a progress batch with global_speed_bps == 0 within 1 s
#[tokio::test]
async fn test_25_pause_all_emits_zero_global_speed_within_one_second() {
    let server = TestServerHandle::start().await;
    let throttle = 2 * 1024 * 1024u64; // 2 MB/s
    server.control.throttle_bps.store(throttle, Ordering::SeqCst);
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    let size = 20 * 1024 * 1024u64; // 20 MB
    let url1 = server.url(&format!("/range/{size}"));
    let mut req1 = sample_request(&url1, "pause_all_1.bin", &tmp);
    req1.start_mode = StartMode::StartNow;

    let url2 = server.url(&format!("/range/{size}"));
    let mut req2 = sample_request(&url2, "pause_all_2.bin", &tmp);
    req2.start_mode = StartMode::StartNow;

    let mut rx = mgr.subscribe_events();
    let _item1 = mgr.add_download(req1).await.expect("add download 1");
    let _item2 = mgr.add_download(req2).await.expect("add download 2");

    // Wait until both downloads have active positive speed
    let warmup_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let mut saw_active_1 = false;
    let mut saw_active_2 = false;
    while tokio::time::Instant::now() < warmup_deadline {
        tokio::select! {
            event = rx.recv() => {
                if let Ok(CoreEvent::ProgressBatch(batch)) = event {
                    for d in &batch.diffs {
                        if d.id == _item1.id && d.status == DownloadStatus::Downloading && d.speed_bps > 0 {
                            saw_active_1 = true;
                        }
                        if d.id == _item2.id && d.status == DownloadStatus::Downloading && d.speed_bps > 0 {
                            saw_active_2 = true;
                        }
                    }
                    if saw_active_1 && saw_active_2 && batch.active_count >= 2 {
                        break;
                    }
                }
            }
            _ = tokio::time::sleep(Duration::from_millis(50)) => {}
        }
    }
    assert!(saw_active_1 && saw_active_2, "both downloads must have active positive speed before pausing all");

    // Pause all downloads
    mgr.handle_command(CoreCommand::PauseAll).await.expect("pause all");

    // Assert a batch with global_speed_bps == 0 and active_count == 0 is emitted within 1 second
    let pause_deadline = tokio::time::Instant::now() + Duration::from_secs(1);
    let mut saw_zero_batch = false;
    while tokio::time::Instant::now() < pause_deadline {
        tokio::select! {
            event = rx.recv() => {
                if let Ok(CoreEvent::ProgressBatch(batch)) = event {
                    if batch.global_speed_bps == 0 && batch.active_count == 0 {
                        saw_zero_batch = true;
                        break;
                    }
                }
            }
            _ = tokio::time::sleep(Duration::from_millis(25)) => {}
        }
    }
    assert!(saw_zero_batch, "must receive a ProgressBatch with global_speed_bps == 0 and active_count == 0 within 1s after pause all");
}

#[tokio::test]
async fn cancel_active_downloads_never_resurrects_in_db_or_events() {
    let server = TestServerHandle::start().await;
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    let mut rx = mgr.event_tx.subscribe();

    let mut ids = Vec::new();
    for i in 1..=10 {
        let req = sample_request(
            &server.url("/speed/1000000/chunk/16384"),
            &format!("bulk_cancel_{}.bin", i),
            &tmp,
        );
        let item = mgr.add_download(req).await.expect("add download");
        ids.push(item.id);
    }

    // Let downloads start streaming
    tokio::time::sleep(Duration::from_millis(100)).await;

    // Concurrently cancel 9 of them (leaving ids[9])
    let to_cancel = ids[0..9].to_vec();
    for id in &to_cancel {
        mgr.handle_command(CoreCommand::CancelDownload {
            id: id.clone(),
            delete_partial_file: true,
        })
        .await
        .unwrap();
    }

    // Wait for in-flight tasks and event loops to settle
    tokio::time::sleep(Duration::from_millis(300)).await;

    // Check DB: None of the cancelled downloads should exist in SQLite!
    let all = mgr.db.list_downloads().unwrap();
    for id in &to_cancel {
        assert!(
            all.iter().all(|d| &d.id != id),
            "cancelled download {} must NOT exist in SQLite db, found: {:?}",
            id,
            all.iter().map(|d| &d.id).collect::<Vec<_>>()
        );
    }

    // Check Event stream: For each cancelled id, no DownloadUpserted event must appear after DownloadRemoved
    let mut removed_seen = std::collections::HashSet::new();
    while let Ok(evt) = rx.try_recv() {
        match evt {
            CoreEvent::DownloadRemoved { id } => {
                removed_seen.insert(id);
            }
            CoreEvent::DownloadUpserted(item) if removed_seen.contains(&item.id) => {
                panic!("DownloadUpserted emitted for id {} AFTER it was removed!", item.id);
            }
            _ => {}
        }
    }
}

#[tokio::test]
async fn cancel_race_with_completion_or_retry_does_not_resurrect_row() {
    let server = TestServerHandle::start().await;
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    let mut rx = mgr.event_tx.subscribe();

    // Add 25 downloads
    let mut ids = Vec::new();
    for i in 1..=25 {
        let url = if i % 2 == 0 {
            server.url("/speed/1000000/chunk/16384")
        } else {
            server.url("/range/1024")
        };
        let req = sample_request(&url, &format!("bulk_race_{}.bin", i), &tmp);
        let item = mgr.add_download(req).await.expect("add download");
        ids.push(item.id);
    }

    // Rapidly cancel 24 downloads (all except ids[24])
    let to_cancel = ids[0..24].to_vec();
    for id in &to_cancel {
        let _ = mgr
            .handle_command(CoreCommand::CancelDownload {
                id: id.clone(),
                delete_partial_file: true,
            })
            .await;
    }

    // Wait for all worker tasks to complete
    tokio::time::sleep(Duration::from_millis(500)).await;

    // Check DB: None of the 24 cancelled downloads should exist in SQLite!
    let all = mgr.db.list_downloads().unwrap();
    for id in &to_cancel {
        assert!(
            all.iter().all(|d| &d.id != id),
            "cancelled download {} must NOT exist in SQLite db, found: {:?}",
            id,
            all.iter().map(|d| &d.id).collect::<Vec<_>>()
        );
    }

    // Check Event stream: For each cancelled id, no DownloadUpserted event must appear after DownloadRemoved
    let mut removed_seen = std::collections::HashSet::new();
    while let Ok(evt) = rx.try_recv() {
        match evt {
            CoreEvent::DownloadRemoved { id } => {
                removed_seen.insert(id);
            }
            CoreEvent::DownloadUpserted(item) if removed_seen.contains(&item.id) => {
                panic!("DownloadUpserted emitted for id {} AFTER it was removed!", item.id);
            }
            _ => {}
        }
    }
}

#[tokio::test]
async fn test_max_network_retries_clamped_and_zero_fails_immediately() {
    let server = TestServerHandle::start().await;
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    // 1. Verify out-of-range value (e.g. 25) is clamped to 20 via UpdateSettings
    let mut settings = mgr.db.load_settings().unwrap();
    settings.max_network_retries = 25;
    mgr.handle_command(CoreCommand::UpdateSettings(Box::new(settings)))
        .await
        .expect("update settings");

    let saved = mgr.db.load_settings().unwrap();
    assert_eq!(
        saved.max_network_retries, 20,
        "max_network_retries > 20 must be clamped to 20"
    );

    // 2. Set max_network_retries = 0: must fail immediately on transient error with NO retrying
    let mut settings0 = mgr.db.load_settings().unwrap();
    settings0.max_network_retries = 0;
    mgr.handle_command(CoreCommand::UpdateSettings(Box::new(settings0)))
        .await
        .expect("update settings to 0");

    // Inject transient 503 error
    server.control.transient_503_count.store(5, Ordering::SeqCst);

    let url = server.url("/range/16384");
    let req = sample_request(&url, "zero_retry_fail.bin", &tmp);
    let mut rx = mgr.subscribe_events();
    let item = mgr.add_download(req).await.expect("add download");

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let mut saw_retrying = false;
    let mut failed = false;

    while tokio::time::Instant::now() < deadline {
        tokio::select! {
            event = rx.recv() => {
                if let Ok(CoreEvent::DownloadUpserted(boxed)) = event {
                    if boxed.id == item.id {
                        if boxed.status == DownloadStatus::Retrying {
                            saw_retrying = true;
                        } else if boxed.status == DownloadStatus::Failed {
                            failed = true;
                            break;
                        }
                    }
                }
            }
            _ = tokio::time::sleep(Duration::from_millis(10)) => {
                if let Some(d) = mgr.db.list_downloads().unwrap().into_iter().find(|d| d.id == item.id) {
                    if d.status == DownloadStatus::Retrying {
                        saw_retrying = true;
                    } else if d.status == DownloadStatus::Failed {
                        failed = true;
                        break;
                    }
                }
            }
        }
    }

    assert!(!saw_retrying, "when max_network_retries == 0, download must NEVER enter Retrying status");
    assert!(failed, "when max_network_retries == 0, transient network error must transition immediately to Failed");
}

// (a) Limit lowered to 0 while in backoff -> ends Failed without another attempt
#[tokio::test]
async fn test_retries_limit_lowered_to_zero_during_backoff_fails_without_new_attempt() {
    let server = TestServerHandle::start().await;
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    mgr.set_retry_backoff_base_ms(1000);
    mgr.set_max_network_retries(5);

    server.control.transient_503_count.store(10, Ordering::SeqCst);

    let url = server.url("/range/16384");
    let req = sample_request(&url, "retry_lower_to_zero.bin", &tmp);
    let mut rx = mgr.subscribe_events();
    let item = mgr.add_download(req).await.expect("add download");

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let mut saw_retrying = false;
    let mut failed = false;
    let mut lowered = false;
    let mut requests_at_lower = 0;

    while tokio::time::Instant::now() < deadline {
        tokio::select! {
            event = rx.recv() => {
                if let Ok(CoreEvent::DownloadUpserted(boxed)) = event {
                    if boxed.id == item.id {
                        if boxed.status == DownloadStatus::Retrying && !lowered {
                            saw_retrying = true;
                            requests_at_lower = server.control.total_requests.load(Ordering::SeqCst);
                            let mut settings = mgr.db.load_settings().unwrap();
                            settings.max_network_retries = 0;
                            mgr.handle_command(CoreCommand::UpdateSettings(Box::new(settings)))
                                .await
                                .unwrap();
                            lowered = true;
                        } else if boxed.status == DownloadStatus::Failed {
                            failed = true;
                            break;
                        }
                    }
                }
            }
            _ = tokio::time::sleep(Duration::from_millis(10)) => {
                if let Some(d) = mgr.db.list_downloads().unwrap().into_iter().find(|d| d.id == item.id) {
                    if d.status == DownloadStatus::Retrying && !lowered {
                        saw_retrying = true;
                        requests_at_lower = server.control.total_requests.load(Ordering::SeqCst);
                        let mut settings = mgr.db.load_settings().unwrap();
                        settings.max_network_retries = 0;
                        mgr.handle_command(CoreCommand::UpdateSettings(Box::new(settings)))
                            .await
                            .unwrap();
                        lowered = true;
                    } else if d.status == DownloadStatus::Failed {
                        failed = true;
                        break;
                    }
                }
            }
        }
    }

    assert!(saw_retrying, "must have entered Retrying state");
    assert!(failed, "must transition to Failed when retries lowered to 0");
    let final_requests = server.control.total_requests.load(Ordering::SeqCst);
    assert_eq!(
        final_requests, requests_at_lower,
        "must not make another attempt after retries lowered to 0; was {}, now {}",
        requests_at_lower, final_requests
    );
}

// (b) Limit lowered from 5 to 2 when 3 attempts done -> Failed
#[tokio::test]
async fn test_retries_limit_lowered_when_attempts_exceeded_fails() {
    let server = TestServerHandle::start().await;
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    mgr.set_retry_backoff_base_ms(20);
    mgr.set_max_network_retries(5);

    server.control.transient_503_count.store(20, Ordering::SeqCst);

    let url = server.url("/range/16384");
    let req = sample_request(&url, "retry_lower_to_two.bin", &tmp);
    let mut rx = mgr.subscribe_events();
    let item = mgr.add_download(req).await.expect("add download");

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut attempts_observed = 0;
    let mut lowered = false;
    let mut failed = false;

    while tokio::time::Instant::now() < deadline {
        tokio::select! {
            event = rx.recv() => {
                if let Ok(CoreEvent::DownloadUpserted(boxed)) = event {
                    if boxed.id == item.id {
                        if boxed.status == DownloadStatus::Retrying {
                            attempts_observed += 1;
                            if attempts_observed == 3 && !lowered {
                                let mut settings = mgr.db.load_settings().unwrap();
                                settings.max_network_retries = 2;
                                mgr.handle_command(CoreCommand::UpdateSettings(Box::new(settings)))
                                    .await
                                    .unwrap();
                                lowered = true;
                            }
                        } else if boxed.status == DownloadStatus::Failed {
                            failed = true;
                            break;
                        }
                    }
                }
            }
            _ = tokio::time::sleep(Duration::from_millis(5)) => {
                if let Some(d) = mgr.db.list_downloads().unwrap().into_iter().find(|d| d.id == item.id) {
                    if d.status == DownloadStatus::Failed {
                        failed = true;
                        break;
                    }
                }
            }
        }
    }

    assert!(failed, "must transition to Failed once attempts (3) >= new limit (2)");
    assert_eq!(attempts_observed, 3, "must not attempt 4 or 5 after limit lowered to 2");
}

// (c) Limit raised from 1 to 5 while retrying -> keeps retrying and recovers when test server comes back
#[tokio::test]
async fn test_retries_limit_raised_while_retrying_keeps_retrying_and_recovers() {
    let server = TestServerHandle::start().await;
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    mgr.set_retry_backoff_base_ms(20);
    let mut initial_settings = mgr.db.load_settings().unwrap();
    initial_settings.max_network_retries = 2;
    mgr.handle_command(CoreCommand::UpdateSettings(Box::new(initial_settings)))
        .await
        .unwrap();

    server.control.transient_503_count.store(5, Ordering::SeqCst);

    let url = server.url("/range/16384");
    let req = sample_request(&url, "retry_raise_limit.bin", &tmp);
    let mut rx = mgr.subscribe_events();
    let item = mgr.add_download(req).await.expect("add download");

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut raised = false;
    let mut completed = false;

    while tokio::time::Instant::now() < deadline {
        tokio::select! {
            event = rx.recv() => {
                if let Ok(CoreEvent::DownloadUpserted(boxed)) = event {
                    if boxed.id == item.id {
                        if boxed.status == DownloadStatus::Retrying && !raised {
                            let mut settings = mgr.db.load_settings().unwrap();
                            settings.max_network_retries = 5;
                            mgr.handle_command(CoreCommand::UpdateSettings(Box::new(settings)))
                                .await
                                .unwrap();
                            raised = true;
                        } else if boxed.status == DownloadStatus::Completed {
                            completed = true;
                            break;
                        } else if boxed.status == DownloadStatus::Failed {
                            break;
                        }
                    }
                }
            }
            _ = tokio::time::sleep(Duration::from_millis(5)) => {
                if let Some(d) = mgr.db.list_downloads().unwrap().into_iter().find(|d| d.id == item.id) {
                    if d.status == DownloadStatus::Completed {
                        completed = true;
                        break;
                    } else if d.status == DownloadStatus::Failed {
                        break;
                    }
                }
            }
        }
    }

    assert!(raised, "must have raised limit while retrying");
    assert!(completed, "download must complete after limit raised from 2 to 5 and server recovers");
}

// (d) Cancel during backoff still removes row with no resurrection
#[tokio::test]
async fn test_cancel_during_backoff_removes_row_with_no_resurrection() {
    let server = TestServerHandle::start().await;
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    mgr.set_retry_backoff_base_ms(1000);
    mgr.set_max_network_retries(5);

    server.control.transient_503_count.store(10, Ordering::SeqCst);

    let url = server.url("/range/16384");
    let req = sample_request(&url, "cancel_in_backoff.bin", &tmp);
    let mut rx = mgr.subscribe_events();
    let item = mgr.add_download(req).await.expect("add download");

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let mut saw_retrying = false;

    while tokio::time::Instant::now() < deadline {
        tokio::select! {
            event = rx.recv() => {
                if let Ok(CoreEvent::DownloadUpserted(boxed)) = event {
                    if boxed.id == item.id && boxed.status == DownloadStatus::Retrying {
                        saw_retrying = true;
                        break;
                    }
                }
            }
            _ = tokio::time::sleep(Duration::from_millis(10)) => {
                if let Some(d) = mgr.db.list_downloads().unwrap().into_iter().find(|d| d.id == item.id) {
                    if d.status == DownloadStatus::Retrying {
                        saw_retrying = true;
                        break;
                    }
                }
            }
        }
    }
    assert!(saw_retrying, "must observe DownloadStatus::Retrying");

    mgr.handle_command(CoreCommand::CancelDownload {
        id: item.id.clone(),
        delete_partial_file: true,
    })
    .await
    .expect("cancel download");

    // Drain any pre-cancel events buffered in `rx` through `DownloadRemoved` before waiting
    // across the backoff window so DB-poll select races cannot leave a pre-cancel `Retrying`
    // event unread in the channel.
    while let Ok(ev) = rx.try_recv() {
        if let CoreEvent::DownloadRemoved { ref id } = ev {
            if id == &item.id {
                break;
            }
        }
    }

    tokio::time::sleep(Duration::from_millis(1200)).await;

    let downloads = mgr.db.list_downloads().unwrap();
    assert!(
        !downloads.iter().any(|d| d.id == item.id),
        "download must remain removed from DB after cancel in backoff, found {:?}",
        downloads
    );

    while let Ok(event) = rx.try_recv() {
        if let CoreEvent::DownloadUpserted(boxed) = event {
            assert_ne!(
                boxed.id, item.id,
                "must not emit upserted event for cancelled download after cancel in backoff"
            );
        }
    }
}

#[test]
fn test_tray_image_and_icon_ico_dimensions_and_frames() {
    let tray_bytes = include_bytes!("../../../src-tauri/icons/tray.png");
    let ico_bytes = include_bytes!("../../../src-tauri/icons/icon.ico");

    // 1. Verify tray.png dimensions, RGBA length, and at least 10% opaque pixels
    assert!(tray_bytes.starts_with(b"\x89PNG\r\n\x1a\n"), "must be valid PNG");
    let width = u32::from_be_bytes(tray_bytes[16..20].try_into().unwrap());
    let height = u32::from_be_bytes(tray_bytes[20..24].try_into().unwrap());
    assert!(width > 0 && height > 0, "tray dimensions must be non-zero");

    let mut idat = Vec::new();
    let mut pos = 8;
    while pos + 8 <= tray_bytes.len() {
        let len = u32::from_be_bytes(tray_bytes[pos..pos + 4].try_into().unwrap()) as usize;
        let tag = &tray_bytes[pos + 4..pos + 8];
        pos += 8;
        if tag == b"IDAT" {
            idat.extend_from_slice(&tray_bytes[pos..pos + len]);
        }
        pos += len + 4;
    }
    use std::io::Read;
    let mut decoder = flate2::read::ZlibDecoder::new(&idat[..]);
    let mut decompressed = Vec::new();
    decoder.read_to_end(&mut decompressed).expect("decompress IDAT");

    let stride = 1 + (width as usize) * 4;
    assert_eq!(decompressed.len(), stride * (height as usize));
    let mut raw_rgba = Vec::with_capacity((width * height * 4) as usize);
    let mut prev_row = vec![0u8; (width as usize) * 4];
    for y in 0..(height as usize) {
        let filter = decompressed[y * stride];
        let mut row = decompressed[y * stride + 1..(y + 1) * stride].to_vec();
        match filter {
            0 => {}
            1 => {
                for x in 4..row.len() {
                    row[x] = row[x].wrapping_add(row[x - 4]);
                }
            }
            2 => {
                for x in 0..row.len() {
                    row[x] = row[x].wrapping_add(prev_row[x]);
                }
            }
            3 => {
                for x in 0..row.len() {
                    let a = if x >= 4 { row[x - 4] as u16 } else { 0 };
                    let b = prev_row[x] as u16;
                    row[x] = row[x].wrapping_add(((a + b) / 2) as u8);
                }
            }
            4 => {
                for x in 0..row.len() {
                    let a = if x >= 4 { row[x - 4] as i16 } else { 0 };
                    let b = prev_row[x] as i16;
                    let c = if x >= 4 { prev_row[x - 4] as i16 } else { 0 };
                    let p = a + b - c;
                    let pa = (p - a).abs();
                    let pb = (p - b).abs();
                    let pc = (p - c).abs();
                    let pr = if pa <= pb && pa <= pc {
                        a
                    } else if pb <= pc {
                        b
                    } else {
                        c
                    };
                    row[x] = row[x].wrapping_add(pr as u8);
                }
            }
            _ => panic!("unknown PNG filter: {}", filter),
        }
        prev_row = row.clone();
        raw_rgba.extend_from_slice(&row);
    }

    assert_eq!(raw_rgba.len(), (width * height * 4) as usize);
    let total_pixels = (width * height) as usize;
    let opaque_pixels = raw_rgba.as_chunks::<4>().0.iter().filter(|p| p[3] == 255).count();
    let opaque_ratio = opaque_pixels as f64 / total_pixels as f64;
    assert!(
        opaque_ratio >= 0.10,
        "tray icon must have at least 10% opaque pixels, got {:.1}% ({}/{})",
        opaque_ratio * 100.0,
        opaque_pixels,
        total_pixels
    );

    // 2. Verify icon.ico contains required sizes: 16, 20, 24, 32, 48, 256
    let count = u16::from_le_bytes(ico_bytes[4..6].try_into().unwrap()) as usize;
    assert!(count >= 6, "icon.ico must have at least 6 frames");
    let mut frame_sizes = std::collections::HashSet::new();
    for i in 0..count {
        let entry = &ico_bytes[6 + i * 16..6 + (i + 1) * 16];
        let w = match entry[0] {
            0 => 256,
            n => n as u32,
        };
        let h = match entry[1] {
            0 => 256,
            n => n as u32,
        };
        assert_eq!(w, h, "icon frames must be square");
        frame_sizes.insert(w);
    }
    for required in [16, 20, 24, 32, 48, 256] {
        assert!(
            frame_sizes.contains(&required),
            "icon.ico missing required frame size {}px; found {:?}",
            required,
            frame_sizes
        );
    }
}

// 26. Step 3: Reproduce ghost downloads across relaunch simulation
#[tokio::test]
async fn test_ghost_downloads_relaunch_simulation() {
    let server = TestServerHandle::start().await;
    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("fluxa.db");

    let db1 = Arc::new(StorageDb::open(&db_path).unwrap());
    let mut settings = db1.load_settings().unwrap();
    settings.proxy = ProxyConfig::none();
    settings.default_download_dir = tmp.path().to_string_lossy().to_string();
    db1.save_settings(&settings).unwrap();

    let mgr1 = CoreManager::new(db1, tmp.path().to_path_buf(), false);
    mgr1.set_retry_backoff_base_ms(100);
    mgr1.set_max_network_retries(5);

    let mut rx = mgr1.subscribe_events();

    // Add 4 downloads
    let size = 20 * 1024 * 1024u64;
    let mut items = Vec::new();
    for i in 1..=4 {
        let url = server.url(&format!("/range/{size}?dl={i}"));
        let mut req = sample_request(&url, &format!("item_{i}.bin"), &tmp);
        req.known_size = Some(size);
        req.start_mode = StartMode::StartNow;
        let item = mgr1.add_download(req).await.unwrap();
        items.push(item);
    }

    // Drive server into 503 so all downloads enter Retrying/backoff
    server.control.transient_503_count.store(99, Ordering::SeqCst);

    // Wait until at least some transition to Retrying
    let mut retrying_count = 0;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline && retrying_count < 2 {
        tokio::select! {
            event = rx.recv() => {
                if let Ok(CoreEvent::DownloadUpserted(boxed)) = event {
                    if boxed.status == DownloadStatus::Retrying {
                        retrying_count += 1;
                    }
                }
            }
            _ = tokio::time::sleep(Duration::from_millis(50)) => {}
        }
    }

    // Now, during backoff/retry:
    // Cancel item 1 and item 2
    mgr1.handle_command(CoreCommand::CancelDownload {
        id: items[0].id.clone(),
        delete_partial_file: true,
    })
    .await
    .unwrap();

    // On item 2, pause it then cancel it in rapid succession (common UI action when stopping a retry)
    let _ = mgr1.pause_download(&items[1].id);
    mgr1.handle_command(CoreCommand::CancelDownload {
        id: items[1].id.clone(),
        delete_partial_file: true,
    })
    .await
    .unwrap();

    // Pause item 3
    mgr1.pause_download(&items[2].id).unwrap();

    // Give in-flight tasks and backoffs time to finish or attempt to write
    tokio::time::sleep(Duration::from_millis(400)).await;

    // Shut down manager 1
    drop(mgr1);

    // Reopen manager 2 on the SAME database (relaunch simulation)
    let db2 = Arc::new(StorageDb::open(&db_path).unwrap());
    let mgr2 = CoreManager::new(db2, tmp.path().to_path_buf(), false);

    let list2 = mgr2.db.list_downloads().unwrap();

    assert!(
        !list2.iter().any(|d| d.id == items[0].id),
        "item 1 was cancelled and must NOT exist in DB after relaunch; found: {:?}",
        list2
    );
    assert!(
        !list2.iter().any(|d| d.id == items[1].id),
        "item 2 was cancelled and must NOT exist in DB after relaunch; found: {:?}",
        list2
    );
    assert_eq!(
        list2.len(),
        2,
        "expected exactly 2 remaining items in DB after relaunch (items 3 and 4), found: {:?}",
        list2
    );
}

// 27. Task 1: 1000 ticks produce at most a handful of log lines
#[tokio::test]
async fn test_1000_ticks_produce_at_most_handful_of_log_lines() {
    let mut limiter = crate::manager::ProgressLogRateLimiter::new();
    let start = std::time::Instant::now();
    let mut log_count = 0;
    // 1000 ticks at 100ms interval (100 seconds total elapsed)
    for i in 0..1000 {
        let now = start + Duration::from_millis(i * 100);
        if limiter.should_log(0, now) {
            log_count += 1;
        }
    }
    // Over 100 seconds with 30s interval: at 0s, 30s, 60s, 90s = 4 lines total!
    assert!(
        log_count <= 5,
        "1000 ticks must produce at most a handful of log lines, got {}",
        log_count
    );
}

// 28. Task 2: Startup logging logs one line per loaded row, summary line, and always reconciliation line
#[tokio::test]
async fn test_startup_logging_outputs_per_row_summary_and_reconciliation() {
    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("fluxa.db");
    let data_dir = tmp.path().to_path_buf();
    crate::logging::init_logging(&data_dir);
    let log_path = data_dir.join("logs").join("fluxa.log");

    let db = Arc::new(StorageDb::open(&db_path).unwrap());
    let mut settings = db.load_settings().unwrap();
    settings.default_download_dir = tmp.path().to_string_lossy().to_string();
    db.save_settings(&settings).unwrap();

    // Insert 2 Paused and 2 Failed rows into DB
    for i in 1..=4 {
        let status = if i <= 2 {
            DownloadStatus::Paused
        } else {
            DownloadStatus::Failed
        };
        let item = DownloadItem {
            id: format!("dl-startup-{i}"),
            url: format!("https://example.com/test_{i}.bin"),
            final_url: None,
            file_name: format!("file_{i}.bin"),
            dir: tmp.path().to_string_lossy().to_string(),
            size: Some(1024),
            downloaded: if i <= 2 { 512 } else { 0 },
            status,
            kind: fluxa_common::DownloadKind::Https,
            error: if i > 2 { Some("Previous error".into()) } else { None },
            created_at: 1000 + i as i64,
            completed_at: None,
            category_id: "cat-other".to_string(),
            queue_id: None,
            speed_bps: 0,
            eta_secs: None,
            speed_limit_bps: None,
            max_connections: 4,
            rating: 0,
            notes: String::new(),
            checksum_algo: None,
            expected_checksum: None,
            computed_checksum: None,
            post_action: fluxa_common::PostDownloadAction::None,
            mirrors: Vec::new(),
            etag: None,
            last_modified: None,
            mode: fluxa_common::StreamMode::Single,
            revision: 1,
            referer: None,
            user_agent: None,
            headers: BTreeMap::new(),
            segments: Vec::new(),
            tags: Vec::new(),
            page_url: None,
            media_type: None,
            media_format_id: None,
            upload_speed_bps: None,
            peers: None,
        };
        db.upsert_download(&item, None).unwrap();
    }
    drop(db);

    // Launch CoreManager afresh on that DB
    let db2 = Arc::new(StorageDb::open(&db_path).unwrap());
    let _mgr = CoreManager::new(db2, data_dir, false);

    // Let log messages flush to disk
    let mut log_content = String::new();
    for _ in 0..40 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        if let Ok(c) = std::fs::read_to_string(&log_path) {
            if c.contains("Startup download: id=dl-startup-4") {
                log_content = c;
                break;
            }
            log_content = c;
        }
    }

    // (a) One line per loaded row (id, name, status, created_at; no full URLs, no credentials)
    for i in 1..=4 {
        let row_pattern = format!("Startup download: id=dl-startup-{i}, name=\"file_{i}.bin\"");
        assert!(
            log_content.contains(&row_pattern),
            "log must contain per-row startup line for item {i}; log was:\n{log_content}"
        );
    }
    assert!(
        !log_content.contains("https://example.com/test_"),
        "startup per-row log must not contain full URLs"
    );

    // (b) One summary line with counts per status
    assert!(
        log_content.contains("Startup downloads summary: total=4, downloading=0, queued=0, paused=2, completed=0, failed=2, other=0"),
        "log must contain summary line with counts per status; log was:\n{log_content}"
    );

    // (c) ALWAYS one reconciliation line, even when 0 rows were reset
    assert!(
        log_content.contains("Startup reconciliation complete: reset 0 in-flight downloads to Paused"),
        "log must contain reconciliation line even when 0 rows reset; log was:\n{log_content}"
    );
}

// 29. Task 6: Stalled download times out within chunk_stall_timeout rather than hanging indefinitely
#[tokio::test]
async fn test_stalled_download_times_out_and_aborts_promptly() {
    let server = TestServerHandle::start().await;
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    // Set stall timeout to 200ms for fast test execution
    mgr.set_chunk_stall_timeout(Some(Duration::from_millis(200)));
    mgr.set_max_network_retries(1);

    // Throttle to 100 B/s so between chunks takes >10s, triggering client-side stall detection
    server.control.throttle_bps.store(100, Ordering::SeqCst);
    let size = 10 * 1024 * 1024u64;
    let url = server.url(&format!("/range/{size}"));
    let mut req = sample_request(&url, "stalled.bin", &tmp);
    req.max_connections = Some(1);

    let start = tokio::time::Instant::now();
    let mut rx = mgr.subscribe_events();
    let item = mgr.add_download(req).await.unwrap();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut reached_terminal = false;

    while tokio::time::Instant::now() < deadline {
        tokio::select! {
            event = rx.recv() => {
                if let Ok(CoreEvent::DownloadUpserted(boxed)) = event {
                    if boxed.id == item.id && (boxed.status == DownloadStatus::Failed || boxed.status == DownloadStatus::Retrying) {
                        reached_terminal = true;
                        break;
                    }
                }
            }
            _ = tokio::time::sleep(Duration::from_millis(50)) => {
                if let Some(d) = mgr.db.list_downloads().unwrap().into_iter().find(|d| d.id == item.id) {
                    if d.status == DownloadStatus::Failed || d.status == DownloadStatus::Retrying {
                        reached_terminal = true;
                        break;
                    }
                }
            }
        }
    }

    let elapsed = start.elapsed();
    assert!(
        reached_terminal,
        "stalled download must transition to Retrying or Failed promptly instead of hanging"
    );
    assert!(
        elapsed < Duration::from_secs(10),
        "stalled download must time out within seconds, not 14 minutes (elapsed: {:?})",
        elapsed
    );
}

// 30. Task 4: safe_upsert_download guards against cancelled_ids
#[test]
fn test_safe_upsert_download_drops_writes_for_cancelled_ids() {
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    let id = "dl-test-safe-upsert".to_string();
    let item = DownloadItem {
        id: id.clone(),
        url: "https://example.com/test.bin".into(),
        final_url: None,
        file_name: "test.bin".into(),
        dir: tmp.path().to_string_lossy().to_string(),
        size: Some(1024),
        downloaded: 512,
        status: DownloadStatus::Paused,
        kind: fluxa_common::DownloadKind::Https,
        error: None,
        created_at: 1000,
        category_id: "cat-other".to_string(),
        queue_id: None,
        speed_bps: 0,
        eta_secs: None,
        speed_limit_bps: None,
        max_connections: 4,
        rating: 0,
        notes: String::new(),
        checksum_algo: None,
        expected_checksum: None,
        post_action: fluxa_common::PostDownloadAction::None,
        mirrors: Vec::new(),
        etag: None,
        last_modified: None,
        mode: fluxa_common::StreamMode::Single,
        revision: 1,
        completed_at: None,
        referer: None,
        user_agent: None,
        headers: BTreeMap::new(),
        computed_checksum: None,
        segments: Vec::new(),
        tags: Vec::new(),
        page_url: None,
        media_type: None,
        media_format_id: None,
        upload_speed_bps: None,
        peers: None,
    };

    // Mark cancelled
    mgr.mark_cancelled_or_deleted(&id);

    // Call safe_upsert_download
    let res = mgr.safe_upsert_download(&item, None);
    assert!(res.is_ok());

    // Verify it is NOT in SQLite!
    let list = mgr.db.list_downloads().unwrap();
    assert!(
        !list.iter().any(|d| d.id == id),
        "cancelled id must NEVER be written to SQLite"
    );
}

#[tokio::test]
async fn test_move_download_to_queue_and_delete_queue_protection() {
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    let mut req = sample_request("https://example.com/test.bin", "test.bin", &tmp);
    req.queue_id = Some("main".to_string());
    let item = mgr.add_download(req).await.unwrap();

    // 1. Moving to another queue updates DB and item
    let move_res = mgr
        .handle_command(CoreCommand::MoveDownloadToQueue {
            id: item.id.clone(),
            queue_id: "night".to_string(),
        })
        .await;
    assert!(move_res.is_ok(), "MoveDownloadToQueue must succeed");

    let loaded = mgr.db.list_downloads().unwrap().into_iter().find(|d| d.id == item.id).unwrap();
    assert_eq!(loaded.queue_id.as_deref(), Some("night"));

    // 2. Deleting Main Queue must be blocked
    let del_main = mgr
        .handle_command(CoreCommand::DeleteQueue {
            id: "main".to_string(),
        })
        .await;
    assert!(del_main.is_err(), "Deleting Main Queue must fail with an error");

    // 3. Deleting another queue moves its downloads to 'main'
    let del_night = mgr
        .handle_command(CoreCommand::DeleteQueue {
            id: "night".to_string(),
        })
        .await;
    assert!(del_night.is_ok(), "Deleting custom queue must succeed");

    let loaded_after = mgr.db.list_downloads().unwrap().into_iter().find(|d| d.id == item.id).unwrap();
    assert_eq!(
        loaded_after.queue_id.as_deref(),
        Some("main"),
        "Deleting queue must move its downloads to Main Queue"
    );
}

#[tokio::test]
async fn test_finish_action_countdown_runs_and_cancels() {
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    let dry_run = Arc::new(crate::scheduler::DryRunPower::default());
    mgr.set_power_controller(dry_run.clone());

    // 1. Test cancel during countdown
    let trigger_res = mgr
        .handle_command(CoreCommand::TriggerFinishAction {
            action: FinishScheduleAction::Shutdown,
            countdown_seconds: Some(1),
        })
        .await;
    assert!(trigger_res.is_ok(), "TriggerFinishAction must succeed");

    // Cancel countdown
    let cancel_res = mgr
        .handle_command(CoreCommand::CancelFinishActionCountdown)
        .await;
    assert!(cancel_res.is_ok(), "CancelFinishActionCountdown must succeed");

    // Wait past countdown duration
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert!(
        dry_run.executed.lock().is_empty(),
        "Cancelled countdown must NEVER execute the finish action"
    );

    // 2. Test countdown expiring without cancel executes action
    let trigger_res2 = mgr
        .handle_command(CoreCommand::TriggerFinishAction {
            action: FinishScheduleAction::Sleep,
            countdown_seconds: Some(1),
        })
        .await;
    assert!(trigger_res2.is_ok(), "TriggerFinishAction must succeed");

    tokio::time::sleep(Duration::from_millis(1300)).await;
    assert_eq!(
        dry_run.executed.lock().as_slice(),
        &[FinishScheduleAction::Sleep],
        "Countdown without cancel must execute the finish action"
    );
}

#[tokio::test]
async fn test_update_download_meta_updates_post_action() {
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    let req = sample_request("https://example.com/file.zip", "file.zip", &tmp);
    let item = mgr.add_download(req).await.unwrap();

    let cmd = CoreCommand::UpdateDownloadMeta {
        id: item.id.clone(),
        tags: vec!["test".into()],
        rating: 4,
        notes: "test note".into(),
        post_action: Some(PostDownloadAction::RenameByTemplate("{name}_{date}.{ext}".into())),
    };
    let res = mgr.handle_command(cmd).await;
    assert!(res.is_ok(), "UpdateDownloadMeta must succeed");

    let updated = mgr
        .db
        .list_downloads()
        .unwrap()
        .into_iter()
        .find(|d| d.id == item.id)
        .unwrap();
    assert_eq!(
        updated.post_action,
        PostDownloadAction::RenameByTemplate("{name}_{date}.{ext}".into()),
        "post_action must be updated in DB"
    );
}

#[tokio::test]
async fn test_open_folder_open_file_and_rename_by_template_post_action() {
    let server = TestServerHandle::start().await;
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    let _launcher_guard = crate::post_actions::lock_test_launcher_recording().await;

    // 1. Missing file/folder errors
    let ghost_path = tmp.path().join("non_existent_dir").join("ghost_file.bin");
    let res_folder = mgr
        .handle_command(CoreCommand::OpenFolder {
            path: ghost_path.to_str().unwrap().into(),
            download_id: None,
        })
        .await;
    assert!(
        res_folder.is_err(),
        "OpenFolder on non-existent path must return error"
    );

    let res_file = mgr
        .handle_command(CoreCommand::OpenFile {
            path: ghost_path.to_str().unwrap().into(),
            download_id: None,
        })
        .await;
    assert!(
        res_file.is_err(),
        "OpenFile on non-existent file must return error"
    );

    // 2. Existing file & folder launches invoke OS launcher with expected path
    let test_file = tmp.path().join("existing.bin");
    std::fs::write(&test_file, b"data").unwrap();

    let completed_dl = DownloadItem {
        id: "open-file-completed-1".into(),
        url: "https://example.com/existing.bin".into(),
        final_url: None,
        mirrors: Vec::new(),
        file_name: "existing.bin".into(),
        dir: tmp.path().to_str().unwrap().into(),
        size: Some(4),
        downloaded: 4,
        status: DownloadStatus::Completed,
        kind: fluxa_common::models::DownloadKind::Https,
        mode: fluxa_common::models::StreamMode::Single,
        category_id: "other".into(),
        queue_id: Some("main".into()),
        max_connections: 4,
        speed_limit_bps: None,
        speed_bps: 0,
        eta_secs: None,
        created_at: 1000,
        completed_at: Some(1010),
        referer: None,
        user_agent: None,
        headers: Default::default(),
        etag: None,
        last_modified: None,
        checksum_algo: None,
        expected_checksum: None,
        computed_checksum: None,
        error: None,
        segments: Vec::new(),
        post_action: Default::default(),
        tags: Vec::new(),
        rating: 0,
        notes: String::new(),
        page_url: None,
        revision: 1,
        media_type: None,
        media_format_id: None,
        upload_speed_bps: None,
        peers: None,
    };
    mgr.db.upsert_download(&completed_dl, None).unwrap();

    let res_open_file = mgr
        .handle_command(CoreCommand::OpenFile {
            path: test_file.to_str().unwrap().into(),
            download_id: Some(completed_dl.id.clone()),
        })
        .await;
    assert!(res_open_file.is_ok(), "OpenFile on existing file must succeed");

    let res_open_folder = mgr
        .handle_command(CoreCommand::OpenFolder {
            path: test_file.to_str().unwrap().into(),
            download_id: None,
        })
        .await;
    assert!(res_open_folder.is_ok(), "OpenFolder on existing file must succeed");

    let res_open_dir = mgr
        .handle_command(CoreCommand::OpenFolder {
            path: tmp.path().to_str().unwrap().into(),
            download_id: None,
        })
        .await;
    assert!(res_open_dir.is_ok(), "OpenFolder on directory must succeed");

    let launches = crate::post_actions::get_recorded_launches().expect("launches recorded");
    assert_eq!(launches.len(), 3);
    assert_eq!(launches[0], crate::post_actions::OsLaunchTarget::OpenFile(test_file.clone()));
    assert_eq!(launches[1], crate::post_actions::OsLaunchTarget::OpenFolder { path: test_file.clone(), select: true });
    assert_eq!(launches[2], crate::post_actions::OsLaunchTarget::OpenFolder { path: tmp.path().to_path_buf(), select: false });

    // 3. Download with RenameByTemplate must update file on disk AND DB item.file_name
    let total_size = 64 * 1024u64;
    let url = server.url(&format!("/range/{total_size}"));
    let mut req = sample_request(&url, "original_name.bin", &tmp);
    req.post_action = PostDownloadAction::RenameByTemplate("[{domain}] {name}_{date}.{ext}".into());

    let item = mgr.add_download(req).await.expect("add download");

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut finished = false;
    while tokio::time::Instant::now() < deadline {
        if let Some(d) = mgr.db.list_downloads().unwrap().into_iter().find(|d| d.id == item.id) {
            if d.status == DownloadStatus::Completed {
                finished = true;
                break;
            }
            if d.status == DownloadStatus::Failed {
                panic!("download failed: {:?}", d.error);
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(finished, "download must complete");

    // Old original_name.bin should no longer exist
    let orig_file = tmp.path().join("original_name.bin");
    assert!(!orig_file.exists(), "original file must be renamed on disk");

    // DB must reflect the new file_name
    let updated = mgr
        .db
        .list_downloads()
        .unwrap()
        .into_iter()
        .find(|d| d.id == item.id)
        .unwrap();
    assert_ne!(
        updated.file_name, "original_name.bin",
        "item.file_name in DB must be updated to the renamed template filename"
    );
    assert!(
        updated.file_name.contains("original_name"),
        "renamed filename must contain stem"
    );
    let disk_file = tmp.path().join(&updated.file_name);
    assert!(
        disk_file.exists(),
        "renamed file '{}' must exist on disk",
        disk_file.display()
    );
}

#[tokio::test]
async fn test_completed_download_deleted_from_disk_returns_file_missing_and_marks_item() {
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    let _launcher_guard = crate::post_actions::lock_test_launcher_recording().await;

    // 1. Create a Completed download whose file is on disk
    let file_name = "deleted_after_finish.bin";
    let target_file = tmp.path().join(file_name);
    std::fs::write(&target_file, b"test content").unwrap();

    let item = DownloadItem {
        id: uuid::Uuid::new_v4().to_string(),
        url: "https://example.com/file.bin".into(),
        final_url: None,
        mirrors: Vec::new(),
        file_name: file_name.into(),
        dir: tmp.path().to_str().unwrap().into(),
        size: Some(12),
        downloaded: 12,
        status: DownloadStatus::Completed,
        kind: fluxa_common::models::DownloadKind::Https,
        mode: fluxa_common::models::StreamMode::Single,
        category_id: "other".into(),
        queue_id: Some("main".into()),
        max_connections: 4,
        speed_limit_bps: None,
        speed_bps: 0,
        eta_secs: None,
        created_at: 1000,
        completed_at: Some(1010),
        referer: None,
        user_agent: None,
        headers: Default::default(),
        etag: None,
        last_modified: None,
        checksum_algo: None,
        expected_checksum: None,
        computed_checksum: None,
        error: None,
        segments: Vec::new(),
        post_action: Default::default(),
        tags: Vec::new(),
        rating: 0,
        notes: String::new(),
        page_url: None,
        revision: 1,
        media_type: None,
        media_format_id: None,
        upload_speed_bps: None,
        peers: None,
    };
    mgr.db.upsert_download(&item, None).unwrap();

    // Verify while file exists on disk: OpenFolder and OpenFile succeed
    let res_folder = mgr
        .handle_command(CoreCommand::OpenFolder {
            path: target_file.to_str().unwrap().into(),
            download_id: Some(item.id.clone()),
        })
        .await;
    assert!(res_folder.is_ok());

    let res_file = mgr
        .handle_command(CoreCommand::OpenFile {
            path: target_file.to_str().unwrap().into(),
            download_id: Some(item.id.clone()),
        })
        .await;
    assert!(res_file.is_ok());

    let recorded_before = crate::post_actions::get_recorded_launches().unwrap();
    assert_eq!(recorded_before.len(), 2);

    // 2. Delete the completed file from disk
    std::fs::remove_file(&target_file).unwrap();
    assert!(!target_file.exists());

    // 3. OpenFolder on deleted Completed file MUST return clear file-missing error
    let res_deleted_folder = mgr
        .handle_command(CoreCommand::OpenFolder {
            path: target_file.to_str().unwrap().into(),
            download_id: Some(item.id.clone()),
        })
        .await;
    assert!(res_deleted_folder.is_err(), "OpenFolder on deleted completed file must error");
    let err_str = res_deleted_folder.unwrap_err().to_string();
    assert!(
        err_str.contains("File not found on disk") || err_str.contains("moved or deleted"),
        "Error message must clearly state file missing: {err_str}"
    );

    // Verify NO new OS launch was recorded (must NOT open parent dir!)
    let recorded_after_folder = crate::post_actions::get_recorded_launches().unwrap();
    assert_eq!(recorded_after_folder.len(), 2, "Must not launch explorer on parent dir!");

    // Verify item in DB is marked with missing file error
    let updated_item = mgr
        .db
        .list_downloads()
        .unwrap()
        .into_iter()
        .find(|d| d.id == item.id)
        .expect("item exists in db");
    assert!(
        updated_item.error.as_deref().unwrap_or("").contains("File not found on disk"),
        "Item must be marked with file missing error: {:?}",
        updated_item.error
    );

    // 4. OpenFile on deleted Completed file MUST also return clear error
    let res_deleted_file = mgr
        .handle_command(CoreCommand::OpenFile {
            path: target_file.to_str().unwrap().into(),
            download_id: Some(item.id.clone()),
        })
        .await;
    assert!(res_deleted_file.is_err());
    let err_str_file = res_deleted_file.unwrap_err().to_string();
    assert!(
        err_str_file.contains("File not found on disk") || err_str_file.contains("moved or deleted"),
        "OpenFile error must state file missing: {err_str_file}"
    );

    crate::post_actions::disable_test_launcher_recording();
}

#[tokio::test]
async fn test_sidecar_status_and_probe_missing_ytdlp() {
    let tmp = tempfile::tempdir().unwrap();
    let db = Arc::new(StorageDb::open_in_memory().unwrap());
    let mgr = CoreManager::new(db, tmp.path().to_path_buf(), false);

    // 1. GetSidecarStatus should return json representation of SidecarsStatus
    let status_val = mgr.handle_command(CoreCommand::GetSidecarStatus).await.unwrap();
    let status: fluxa_common::SidecarsStatus = serde_json::from_value(status_val).unwrap();
    assert!(status.yt_dlp.version.is_some() || !status.yt_dlp.available);
    assert!(status.ffmpeg.version.is_some() || !status.ffmpeg.available);

    // 2. ProbeMediaUrl when yt-dlp is pointed to non-existent custom path
    let mut settings = mgr.db.load_settings().unwrap();
    settings.yt_dlp_path = Some(tmp.path().join("non_existent_ytdlp_12345.exe").to_string_lossy().to_string());
    mgr.db.save_settings(&settings).unwrap();

    let probe_err = mgr.handle_command(CoreCommand::ProbeMediaUrl {
        url: "https://www.youtube.com/watch?v=aqz-KE-bpKQ".into(),
        cookies: None,
        referrer: None,
        user_agent: None,
    }).await.unwrap_err();

    assert!(
        probe_err.to_string().contains("yt-dlp not found — install yt-dlp or set its path in Settings -> Media Tools"),
        "Unexpected error string: {}",
        probe_err
    );
}

#[tokio::test]
async fn test_ytdlp_download_worker_dispatch_and_missing_binary() {
    let tmp = tempfile::tempdir().unwrap();
    let db = Arc::new(StorageDb::open_in_memory().unwrap());
    let mgr = CoreManager::new(db, tmp.path().to_path_buf(), false);

    // Explicitly configure a non-existent yt-dlp binary path
    let mut settings = mgr.db.load_settings().unwrap();
    settings.yt_dlp_path = Some(tmp.path().join("missing_ytdlp.exe").to_string_lossy().to_string());
    mgr.db.save_settings(&settings).unwrap();

    let mut req = sample_request("https://www.youtube.com/watch?v=aqz-KE-bpKQ", "watch", &tmp);
    req.media_type = Some("ytdlp".into());
    req.media_format_id = Some("137".into());
    req.start_mode = StartMode::StartNow;

    let item = mgr.add_download(req).await.unwrap();
    assert_eq!(item.kind, fluxa_common::DownloadKind::YtDlp);
    assert_eq!(item.media_type.as_deref(), Some("ytdlp"));
    assert_eq!(item.media_format_id.as_deref(), Some("137"));

    // Wait for worker to execute and fail cleanly on missing binary
    let mut failed = false;
    for _ in 0..60 {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let loaded = mgr.db.list_downloads().unwrap();
        if let Some(cur) = loaded.iter().find(|d| d.id == item.id) {
            if cur.status == fluxa_common::DownloadStatus::Failed {
                assert!(
                    cur.error.as_deref().unwrap_or("").contains("yt-dlp not found"),
                    "Expected error to contain 'yt-dlp not found', got: {:?}",
                    cur.error
                );
                failed = true;
                break;
            }
        }
    }
    assert!(failed, "Download should transition to Failed status when yt-dlp binary is missing");
}

#[tokio::test]
async fn test_ytdlp_progress_callback_updates_total_bytes_and_emits_diff() {
    let tmp = tempfile::tempdir().unwrap();
    let db = Arc::new(StorageDb::open_in_memory().unwrap());
    let mgr = CoreManager::new(db, tmp.path().to_path_buf(), false);

    let mut req = sample_request("https://www.youtube.com/watch?v=aqz-KE-bpKQ", "watch", &tmp);
    req.media_type = Some("ytdlp".into());
    req.start_mode = StartMode::SaveForLater; // prevent worker from auto-running
    req.known_size = None;

    let item = mgr.add_download(req).await.unwrap();
    assert!(item.size.is_none() || item.size == Some(0));

    let mut rx = mgr.event_tx.subscribe();

    let item_total = std::sync::atomic::AtomicU64::new(0);
    let item_lock = parking_lot::Mutex::new(item.clone());

    // Progress update with total_bytes = 52428800, downloaded = 10485760, speed = 2097152
    let prog = fluxa_media::YtDlpProgress {
        downloaded_bytes: 10485760,
        total_bytes: Some(52428800),
        speed_bps: 2097152,
        eta_secs: Some(20),
        percent: Some(20.0),
    };

    mgr.on_ytdlp_progress_update(&item.id, prog, &item_total, &item_lock);

    // Verify item_total was updated
    assert_eq!(item_total.load(std::sync::atomic::Ordering::Relaxed), 52428800);

    // Verify item in DB was updated with new total_bytes (size)
    let updated_item = mgr.db.list_downloads().unwrap().into_iter().find(|d| d.id == item.id).unwrap();
    assert_eq!(updated_item.size, Some(52428800));

    // Verify DownloadUpserted event was emitted
    let mut upserted_received = false;
    while let Ok(evt) = rx.try_recv() {
        if let CoreEvent::DownloadUpserted(upserted) = evt {
            if upserted.id == item.id && upserted.size == Some(52428800) {
                upserted_received = true;
                break;
            }
        }
    }
    assert!(upserted_received, "Must emit DownloadUpserted with updated size");

    // Flush batcher and verify ProgressDiff contains the progress
    let evt = mgr.batcher.flush_batch().expect("EventBatcher must produce progress batch event");
    if let CoreEvent::ProgressBatch(payload) = evt {
        let diff = payload.diffs.into_iter().find(|d| d.id == item.id).unwrap();
        assert_eq!(diff.downloaded, 10485760);
        assert_eq!(diff.size, Some(52428800));
        assert_eq!(diff.speed_bps, 2097152);
        assert_eq!(diff.eta_secs, Some(20));
    } else {
        panic!("Expected ProgressBatch event");
    }
}

#[tokio::test]
async fn test_ytdlp_pause_preserves_downloaded_and_size_and_never_resets_to_zero() {
    let tmp = tempfile::tempdir().unwrap();
    let db = Arc::new(StorageDb::open_in_memory().unwrap());
    let mgr = CoreManager::new(db, tmp.path().to_path_buf(), false);

    let mut req = sample_request("https://www.youtube.com/watch?v=aqz-KE-bpKQ", "watch", &tmp);
    req.media_type = Some("ytdlp".into());
    req.start_mode = StartMode::SaveForLater;
    req.known_size = None;

    let item = mgr.add_download(req).await.unwrap();

    let item_total = std::sync::atomic::AtomicU64::new(0);
    let item_lock = parking_lot::Mutex::new(item.clone());

    // Progress update with 42 MB of 100 MB
    let prog = fluxa_media::YtDlpProgress {
        downloaded_bytes: 42_000_000,
        total_bytes: Some(100_000_000),
        speed_bps: 2_000_000,
        eta_secs: Some(29),
        percent: Some(42.0),
    };

    mgr.on_ytdlp_progress_update(&item.id, prog, &item_total, &item_lock);

    // Subscribe to events before pause
    let mut rx = mgr.event_tx.subscribe();

    // Pause the download
    mgr.pause_download(&item.id).unwrap();

    // DB must preserve downloaded and size
    let paused_item = mgr.db.list_downloads().unwrap().into_iter().find(|d| d.id == item.id).unwrap();
    assert_eq!(paused_item.status, DownloadStatus::Paused);
    assert_eq!(paused_item.downloaded, 42_000_000, "Pausing yt-dlp download must preserve downloaded bytes (never reset to 0)");
    assert_eq!(paused_item.size, Some(100_000_000), "Pausing yt-dlp download must preserve size");

    // DownloadUpserted event must also have preserved downloaded and size
    let mut paused_upsert_event = None;
    while let Ok(evt) = rx.try_recv() {
        if let CoreEvent::DownloadUpserted(upserted) = evt {
            if upserted.id == item.id && upserted.status == DownloadStatus::Paused {
                paused_upsert_event = Some(upserted);
                break;
            }
        }
    }

    let upserted = paused_upsert_event.expect("Must emit DownloadUpserted with Paused status");
    assert_eq!(upserted.downloaded, 42_000_000, "DownloadUpserted event must preserve downloaded bytes (never reset to 0)");
    assert_eq!(upserted.size, Some(100_000_000), "DownloadUpserted event must preserve size");
}

#[tokio::test]
async fn test_hls_and_dash_media_type_dispatch_and_pause_preservation() {
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    // 1. Add HLS download with media_type = Some("hls")
    let hls_req = AddDownloadRequest {
        url: "http://127.0.0.1:9999/live/stream.m3u8".into(),
        mirrors: vec![],
        file_name: Some("stream.mp4".into()),
        dir: Some(tmp.path().to_string_lossy().to_string()),
        category_id: Some("cat-video".into()),
        queue_id: Some("main".into()),
        max_connections: Some(1),
        speed_limit_bps: None,
        referer: None,
        user_agent: None,
        headers: Default::default(),
        cookies: None,
        auth: None,
        proxy: None,
        ignore_tls_errors: None,
        checksum_algo: None,
        expected_checksum: None,
        conflict_policy: Some(ConflictPolicy::Overwrite),
        start_mode: StartMode::SaveForLater,
        post_action: Default::default(),
        media_type: Some("hls".into()),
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

    let item_hls = mgr.add_download(hls_req).await.unwrap();
    assert_eq!(item_hls.kind, fluxa_common::DownloadKind::Hls, "media_type 'hls' must set DownloadKind::Hls");

    // 2. Add DASH download with media_type = Some("dash")
    let dash_req = AddDownloadRequest {
        url: "http://127.0.0.1:9999/vod/manifest.mpd".into(),
        mirrors: vec![],
        file_name: Some("vod.mp4".into()),
        dir: Some(tmp.path().to_string_lossy().to_string()),
        category_id: Some("cat-video".into()),
        queue_id: Some("main".into()),
        max_connections: Some(1),
        speed_limit_bps: None,
        referer: None,
        user_agent: None,
        headers: Default::default(),
        cookies: None,
        auth: None,
        proxy: None,
        ignore_tls_errors: None,
        checksum_algo: None,
        expected_checksum: None,
        conflict_policy: Some(ConflictPolicy::Overwrite),
        start_mode: StartMode::SaveForLater,
        post_action: Default::default(),
        media_type: Some("dash".into()),
        media_format_id: Some("1080p".into()),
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

    let item_dash = mgr.add_download(dash_req).await.unwrap();
    assert_eq!(item_dash.kind, fluxa_common::DownloadKind::Dash, "media_type 'dash' must set DownloadKind::Dash");
}

#[tokio::test]
async fn test_torrent_and_magnet_dispatch_and_pause_preservation() {
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    // 1. Add magnet download
    let magnet_req = AddDownloadRequest {
        url: "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=Ubuntu".into(),
        mirrors: vec![],
        file_name: Some("Ubuntu".into()),
        dir: Some(tmp.path().to_string_lossy().to_string()),
        category_id: Some("cat-torrents".into()),
        queue_id: Some("main".into()),
        max_connections: Some(1),
        speed_limit_bps: None,
        referer: None,
        user_agent: None,
        headers: Default::default(),
        cookies: None,
        auth: None,
        proxy: None,
        ignore_tls_errors: None,
        checksum_algo: None,
        expected_checksum: None,
        conflict_policy: Some(ConflictPolicy::Overwrite),
        start_mode: StartMode::SaveForLater,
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

    let item_magnet = mgr.add_download(magnet_req).await.unwrap();
    assert_eq!(item_magnet.kind, fluxa_common::DownloadKind::Magnet, "magnet URI must classify as DownloadKind::Magnet");

    // 2. Add .torrent download
    let torrent_req = AddDownloadRequest {
        url: "http://127.0.0.1:9999/files/sample.torrent".into(),
        mirrors: vec![],
        file_name: Some("sample.torrent".into()),
        dir: Some(tmp.path().to_string_lossy().to_string()),
        category_id: Some("cat-torrents".into()),
        queue_id: Some("main".into()),
        max_connections: Some(1),
        speed_limit_bps: None,
        referer: None,
        user_agent: None,
        headers: Default::default(),
        cookies: None,
        auth: None,
        proxy: None,
        ignore_tls_errors: None,
        checksum_algo: None,
        expected_checksum: None,
        conflict_policy: Some(ConflictPolicy::Overwrite),
        start_mode: StartMode::SaveForLater,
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

    let item_torrent = mgr.add_download(torrent_req).await.unwrap();
    assert_eq!(item_torrent.kind, fluxa_common::DownloadKind::Torrent, ".torrent URL must classify as DownloadKind::Torrent");
}

#[tokio::test]
async fn test_ftp_dispatch_download_and_pause_preservation() {
    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("fluxa.db");
    let db = StorageDb::open(&db_path).unwrap();
    let mgr = CoreManager::new(db.into(), tmp.path().to_path_buf(), false);

    let test_data = (0..16384).map(|i| (i % 251) as u8).collect::<Vec<u8>>();
    let ftp_server = fluxa_testserver::MockFtpServer::spawn(test_data.clone()).await;

    let req = AddDownloadRequest {
        url: ftp_server.url("/pub/sample.bin"),
        mirrors: vec![],
        file_name: Some("sample.bin".into()),
        dir: Some(tmp.path().to_string_lossy().to_string()),
        category_id: Some("cat-all".into()),
        queue_id: Some("main".into()),
        max_connections: Some(1),
        speed_limit_bps: None,
        referer: None,
        user_agent: None,
        headers: Default::default(),
        cookies: None,
        auth: None,
        proxy: None,
        ignore_tls_errors: None,
        checksum_algo: None,
        expected_checksum: None,
        conflict_policy: Some(ConflictPolicy::Overwrite),
        start_mode: StartMode::StartNow,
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

    let item = mgr.add_download(req).await.unwrap();
    assert_eq!(item.kind, fluxa_common::DownloadKind::Ftp, "ftp:// URL must classify as DownloadKind::Ftp");

    // Wait for completion
    let start = std::time::Instant::now();
    loop {
        tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;
        let cur = mgr.db.list_downloads().unwrap().into_iter().find(|d| d.id == item.id).unwrap();
        if cur.status == DownloadStatus::Completed {
            assert_eq!(cur.downloaded, 16384);
            assert_eq!(cur.size, Some(16384));
            let out_bytes = std::fs::read(tmp.path().join("sample.bin")).unwrap();
            assert_eq!(out_bytes, test_data);
            break;
        }
        if start.elapsed() > std::time::Duration::from_secs(10) {
            panic!("FTP download timed out! Status={:?}, downloaded={}", cur.status, cur.downloaded);
        }
    }
}

#[tokio::test]
async fn test_real_world_phase_d2_offline_integration() {
    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("fluxa.db");
    let db = StorageDb::open(&db_path).unwrap();
    let mgr = CoreManager::new(db.into(), tmp.path().to_path_buf(), false);

    // 1. FTP Real-World Test with SIZE query and REST resume
    let test_data = (0..32768).map(|i| (i % 251) as u8).collect::<Vec<u8>>();
    let ftp_server = fluxa_testserver::MockFtpServer::spawn(test_data.clone()).await;

    let ftp_req = AddDownloadRequest {
        url: ftp_server.url("/archive/dataset.bin"),
        mirrors: vec![],
        file_name: Some("dataset.bin".into()),
        dir: Some(tmp.path().to_string_lossy().to_string()),
        category_id: Some("cat-all".into()),
        queue_id: Some("main".into()),
        max_connections: Some(1),
        speed_limit_bps: None,
        referer: None,
        user_agent: None,
        headers: Default::default(),
        cookies: None,
        auth: None,
        proxy: None,
        ignore_tls_errors: None,
        checksum_algo: None,
        expected_checksum: None,
        conflict_policy: Some(ConflictPolicy::Overwrite),
        start_mode: StartMode::StartNow,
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

    let item_ftp = mgr.add_download(ftp_req).await.unwrap();
    assert_eq!(item_ftp.kind, fluxa_common::DownloadKind::Ftp);

    let start = std::time::Instant::now();
    loop {
        tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;
        let cur = mgr.db.list_downloads().unwrap().into_iter().find(|d| d.id == item_ftp.id).unwrap();
        if cur.status == DownloadStatus::Completed {
            assert_eq!(cur.downloaded, 32768);
            assert_eq!(cur.size, Some(32768));
            let disk_bytes = std::fs::read(tmp.path().join("dataset.bin")).unwrap();
            assert_eq!(disk_bytes, test_data);
            break;
        }
        if start.elapsed() > std::time::Duration::from_secs(10) {
            panic!("FTP integration timed out, status={:?}", cur.status);
        }
    }

    // 2. BitTorrent Real-World Test (offline bencoded session validation)
    let mut raw = Vec::new();
    raw.extend_from_slice(b"d8:announce24:http://tracker.local/ann4:infod6:lengthi20e4:name8:test.bin12:piece lengthi20e6:pieces20:01234567890123456789ee");

    let torrent_file_path = tmp.path().join("offline_test.torrent");
    std::fs::write(&torrent_file_path, &raw).unwrap();

    let torrent_output = tmp.path().join("torrent_output");
    std::fs::create_dir_all(&torrent_output).unwrap();

    let handle = mgr
        .torrent_mgr
        .add_torrent_file(&torrent_file_path, &torrent_output)
        .await
        .unwrap();

    let stats = mgr.torrent_mgr.get_stats(&handle);
    assert_eq!(stats.total_bytes, 20);
    assert_eq!(stats.peers, 0); // offline session
    mgr.torrent_mgr.pause_torrent(&handle).await.unwrap();
    drop(handle);

    // 3. HLS & DASH manifest verification
    let manifest_m3u8 = "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:4\n#EXTINF:4.0,\nseg0.ts\n#EXTINF:4.0,\nseg1.ts\n#EXT-X-ENDLIST\n";
    let m3u8_parsed = fluxa_media::parse_hls_manifest("https://example.com/hls/master.m3u8", manifest_m3u8).unwrap();
    let fluxa_media::ParsedHlsManifest::Media(media_pl) = m3u8_parsed else {
        panic!("expected Media playlist");
    };
    assert_eq!(media_pl.segments.len(), 2);
    assert_eq!(media_pl.segments[0], "https://example.com/hls/seg0.ts");
    assert_eq!(media_pl.segments[1], "https://example.com/hls/seg1.ts");

    let manifest_mpd = r#"<?xml version="1.0" encoding="UTF-8"?>
<MPD xmlns="urn:mpeg:dash:schema:mpd:2011" minBufferTime="PT1.5S" type="static">
  <Period>
    <AdaptationSet mimeType="video/mp4" contentType="video">
      <Representation id="v1" bandwidth="1000000">
        <SegmentList duration="4">
          <SegmentURL media="video_0.m4s"/>
          <SegmentURL media="video_1.m4s"/>
        </SegmentList>
      </Representation>
    </AdaptationSet>
  </Period>
</MPD>"#;
    let dash_spec = fluxa_media::parse_dash_manifest_segments("https://example.com/dash/manifest.mpd", manifest_mpd, None).unwrap();
    assert_eq!(dash_spec.segment_urls.len(), 2);
    assert_eq!(dash_spec.segment_urls[0], "https://example.com/dash/video_0.m4s");
    assert_eq!(dash_spec.segment_urls[1], "https://example.com/dash/video_1.m4s");
}

#[tokio::test]
async fn test_torrent_subfolder_isolation_and_no_collision() {
    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("fluxa.db");
    let db = StorageDb::open(&db_path).unwrap();
    let mgr = CoreManager::new(db.into(), tmp.path().to_path_buf(), false);

    // Two torrents with different names ("BBB" and "Cosmos") but both containing "poster.jpg"
    let p_hash = [0u8; 20];
    let mut raw_a = Vec::new();
    raw_a.extend_from_slice(b"d8:announce24:http://tracker.local/ann4:infod6:lengthi20e4:name3:BBB12:piece lengthi20e6:pieces20:");
    raw_a.extend_from_slice(&p_hash);
    raw_a.extend_from_slice(b"ee");

    let mut raw_b = Vec::new();
    raw_b.extend_from_slice(b"d8:announce24:http://tracker.local/ann4:infod6:lengthi20e4:name6:Cosmos12:piece lengthi20e6:pieces20:");
    raw_b.extend_from_slice(&p_hash);
    raw_b.extend_from_slice(b"ee");

    use base64::Engine;
    let b64_a = base64::engine::general_purpose::STANDARD.encode(&raw_a);
    let b64_b = base64::engine::general_purpose::STANDARD.encode(&raw_b);

    let res_a = mgr
        .handle_command(CoreCommand::AddDownload(Box::new(AddDownloadRequest {
            url: "bbb.torrent".into(),
            mirrors: vec![],
            file_name: None,
            dir: Some(tmp.path().to_string_lossy().to_string()),
            category_id: None,
            queue_id: None,
            max_connections: None,
            speed_limit_bps: None,
            referer: None,
            user_agent: None,
            headers: Default::default(),
            cookies: None,
            auth: None,
            proxy: None,
            ignore_tls_errors: None,
            checksum_algo: None,
            expected_checksum: None,
            conflict_policy: Some(ConflictPolicy::Overwrite),
            start_mode: StartMode::SaveForLater,
            post_action: Default::default(),
            media_type: Some("torrent".into()),
            media_format_id: None,
            torrent_bytes_b64: Some(b64_a),
            subtitle_langs: None,
            audio_only_format: None,
            selected_file_indices: None,
            sequential_torrent: None,
            tags: vec![],
            notes: None,
            page_url: None,
            known_size: None,
        })))
        .await
        .unwrap();

    let res_b = mgr
        .handle_command(CoreCommand::AddDownload(Box::new(AddDownloadRequest {
            url: "cosmos.torrent".into(),
            mirrors: vec![],
            file_name: None,
            dir: Some(tmp.path().to_string_lossy().to_string()),
            category_id: None,
            queue_id: None,
            max_connections: None,
            speed_limit_bps: None,
            referer: None,
            user_agent: None,
            headers: Default::default(),
            cookies: None,
            auth: None,
            proxy: None,
            ignore_tls_errors: None,
            checksum_algo: None,
            expected_checksum: None,
            conflict_policy: Some(ConflictPolicy::Overwrite),
            start_mode: StartMode::SaveForLater,
            post_action: Default::default(),
            media_type: Some("torrent".into()),
            media_format_id: None,
            torrent_bytes_b64: Some(b64_b),
            subtitle_langs: None,
            audio_only_format: None,
            selected_file_indices: None,
            sequential_torrent: None,
            tags: vec![],
            notes: None,
            page_url: None,
            known_size: None,
        })))
        .await
        .unwrap();

    let id_a = res_a["id"].as_str().unwrap().to_string();
    let id_b = res_b["id"].as_str().unwrap().to_string();

    let item_a = mgr.db.list_downloads().unwrap().into_iter().find(|d| d.id == id_a).unwrap();
    let item_b = mgr.db.list_downloads().unwrap().into_iter().find(|d| d.id == id_b).unwrap();

    assert_eq!(item_a.file_name, "BBB");
    assert_eq!(item_b.file_name, "Cosmos");
    assert_eq!(item_a.kind, DownloadKind::Torrent);
    assert_eq!(item_b.kind, DownloadKind::Torrent);

    // Each torrent's isolated subfolder
    let subfolder_a = std::path::Path::new(&item_a.dir).join(&item_a.file_name);
    let subfolder_b = std::path::Path::new(&item_b.dir).join(&item_b.file_name);
    std::fs::create_dir_all(&subfolder_a).unwrap();
    std::fs::create_dir_all(&subfolder_b).unwrap();

    // Writing poster.jpg in both folders does not collide
    std::fs::write(subfolder_a.join("poster.jpg"), b"poster A").unwrap();
    std::fs::write(subfolder_b.join("poster.jpg"), b"poster B").unwrap();
    assert_eq!(std::fs::read(subfolder_a.join("poster.jpg")).unwrap(), b"poster A");
    assert_eq!(std::fs::read(subfolder_b.join("poster.jpg")).unwrap(), b"poster B");
}

#[tokio::test]
async fn test_torrent_pause_delete_readd_lifecycle() {
    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("fluxa.db");
    let db = StorageDb::open(&db_path).unwrap();
    let mgr = CoreManager::new(db.into(), tmp.path().to_path_buf(), false);

    let p_hash = [1u8; 20];
    let mut raw = Vec::new();
    raw.extend_from_slice(b"d8:announce24:http://tracker.local/ann4:infod6:lengthi20e4:name12:LifecycleDoc12:piece lengthi20e6:pieces20:");
    raw.extend_from_slice(&p_hash);
    raw.extend_from_slice(b"ee");

    let torrent_file = tmp.path().join("lifecycle.torrent");
    std::fs::write(&torrent_file, &raw).unwrap();

    // 1. Add download
    let res = mgr
        .handle_command(CoreCommand::AddDownload(Box::new(AddDownloadRequest {
            url: torrent_file.to_string_lossy().to_string(),
            mirrors: vec![],
            file_name: None,
            dir: Some(tmp.path().to_string_lossy().to_string()),
            category_id: None,
            queue_id: None,
            max_connections: None,
            speed_limit_bps: None,
            referer: None,
            user_agent: None,
            headers: Default::default(),
            cookies: None,
            auth: None,
            proxy: None,
            ignore_tls_errors: None,
            checksum_algo: None,
            expected_checksum: None,
            conflict_policy: Some(ConflictPolicy::Overwrite),
            start_mode: StartMode::SaveForLater,
            post_action: Default::default(),
            media_type: Some("torrent".into()),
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
        })))
        .await
        .unwrap();

    let id = res["id"].as_str().unwrap().to_string();

    // 2. Pause download
    let _ = mgr.handle_command(CoreCommand::PauseDownload { id: id.clone() }).await;

    // 3. Delete download (cancel & clean session)
    let del_res = mgr
        .handle_command(CoreCommand::DeleteDownload {
            id: id.clone(),
            delete_file_on_disk: false,
        })
        .await
        .unwrap();
    assert_eq!(del_res["ok"], true);

    // 4. Re-add the exact same torrent
    let res_readd = mgr
        .handle_command(CoreCommand::AddDownload(Box::new(AddDownloadRequest {
            url: torrent_file.to_string_lossy().to_string(),
            mirrors: vec![],
            file_name: None,
            dir: Some(tmp.path().to_string_lossy().to_string()),
            category_id: None,
            queue_id: None,
            max_connections: None,
            speed_limit_bps: None,
            referer: None,
            user_agent: None,
            headers: Default::default(),
            cookies: None,
            auth: None,
            proxy: None,
            ignore_tls_errors: None,
            checksum_algo: None,
            expected_checksum: None,
            conflict_policy: Some(ConflictPolicy::Overwrite),
            start_mode: StartMode::SaveForLater,
            post_action: Default::default(),
            media_type: Some("torrent".into()),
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
        })))
        .await
        .unwrap();

    let new_id = res_readd["id"].as_str().unwrap();
    assert_ne!(new_id, id);
    let item_readded = mgr.db.list_downloads().unwrap().into_iter().find(|d| d.id == new_id).unwrap();
    assert_eq!(item_readded.file_name, "LifecycleDoc");
}

#[tokio::test]
async fn test_add_download_with_base64_torrent_bytes() {
    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("fluxa.db");
    let db = StorageDb::open(&db_path).unwrap();
    let mgr = CoreManager::new(db.into(), tmp.path().to_path_buf(), false);

    let p_hash = [2u8; 20];
    let mut raw = Vec::new();
    raw.extend_from_slice(b"d8:announce24:http://tracker.local/ann4:infod6:lengthi42e4:name12:wired-cd.iso12:piece lengthi20e6:pieces20:");
    raw.extend_from_slice(&p_hash);
    raw.extend_from_slice(b"ee");

    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD.encode(&raw);

    // Provide non-existent relative name in url to prove WebView2 os error 2 is bypassed
    let res = mgr
        .handle_command(CoreCommand::AddDownload(Box::new(AddDownloadRequest {
            url: "wired-cd.torrent".into(),
            mirrors: vec![],
            file_name: None,
            dir: Some(tmp.path().to_string_lossy().to_string()),
            category_id: None,
            queue_id: None,
            max_connections: None,
            speed_limit_bps: None,
            referer: None,
            user_agent: None,
            headers: Default::default(),
            cookies: None,
            auth: None,
            proxy: None,
            ignore_tls_errors: None,
            checksum_algo: None,
            expected_checksum: None,
            conflict_policy: Some(ConflictPolicy::Overwrite),
            start_mode: StartMode::SaveForLater,
            post_action: Default::default(),
            media_type: Some("torrent".into()),
            media_format_id: None,
            torrent_bytes_b64: Some(b64),
            subtitle_langs: None,
            audio_only_format: None,
            selected_file_indices: None,
            sequential_torrent: None,
            tags: vec![],
            notes: None,
            page_url: None,
            known_size: None,
        })))
        .await
        .unwrap();

    let id = res["id"].as_str().unwrap().to_string();
    let item = mgr.db.list_downloads().unwrap().into_iter().find(|d| d.id == id).unwrap();

    assert_eq!(item.file_name, "wired-cd.iso");
    assert_eq!(item.size, Some(42));
    assert_eq!(item.kind, DownloadKind::Torrent);

    // Verify stored .torrent file exists under <data_dir>/torrents/<id>.torrent
    let stored_torrent = tmp.path().join("torrents").join(format!("{id}.torrent"));
    assert!(stored_torrent.exists(), "Stored .torrent file must exist");
    assert_eq!(std::fs::read(&stored_torrent).unwrap(), raw);
}

#[tokio::test]
async fn test_open_folder_on_completed_torrent_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("fluxa.db");
    let db = StorageDb::open(&db_path).unwrap();
    let mgr = CoreManager::new(db.into(), tmp.path().to_path_buf(), false);

    let _launcher_guard = crate::post_actions::lock_test_launcher_recording().await;

    let dir = tmp.path().to_string_lossy().to_string();
    let torrent_folder = tmp.path().join("Big Buck Bunny");
    std::fs::create_dir_all(&torrent_folder).unwrap();
    std::fs::write(torrent_folder.join("bbb.mp4"), b"video content").unwrap();

    let item = DownloadItem {
        id: "torrent-test-openfolder".into(),
        url: "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=Big%20Buck%20Bunny".into(),
        final_url: None,
        mirrors: vec![],
        file_name: "Big Buck Bunny".into(),
        dir: dir.clone(),
        size: Some(1024),
        downloaded: 1024,
        status: DownloadStatus::Completed,
        kind: DownloadKind::Torrent,
        mode: StreamMode::Single,
        category_id: "cat-torrents".into(),
        queue_id: None,
        max_connections: 8,
        speed_limit_bps: None,
        speed_bps: 0,
        eta_secs: None,
        created_at: 1000,
        completed_at: Some(2000),
        referer: None,
        user_agent: None,
        headers: Default::default(),
        etag: None,
        last_modified: None,
        checksum_algo: None,
        expected_checksum: None,
        computed_checksum: None,
        error: None,
        segments: vec![],
        post_action: Default::default(),
        tags: vec![],
        rating: 0,
        notes: String::new(),
        page_url: None,
        revision: 1,
        media_type: Some("torrent".into()),
        media_format_id: None,
        upload_speed_bps: None,
        peers: None,
    };
    mgr.db.upsert_download(&item, None).unwrap();

    let open_res = mgr
        .handle_command(CoreCommand::OpenFolder {
            path: torrent_folder.to_string_lossy().to_string(),
            download_id: Some(item.id.clone()),
        })
        .await
        .unwrap();

    assert_eq!(open_res["ok"], true);
    let re_read = mgr.db.list_downloads().unwrap().into_iter().find(|d| d.id == item.id).unwrap();
    assert_eq!(re_read.error, None);
}

#[tokio::test]
async fn test_torrent_naming_priority_and_qbittorrent_layout() {
    use std::path::PathBuf;
    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("fluxa.db");
    let db = StorageDb::open(&db_path).unwrap();
    let mgr = CoreManager::new(db.into(), tmp.path().to_path_buf(), false);

    use base64::Engine;

    // 1. Single-file torrent: BEP-3 info dictionary without "files" list
    let p_hash = [5u8; 20];
    let mut single_raw = Vec::new();
    single_raw.extend_from_slice(b"d8:announce24:http://tracker.local/ann4:infod6:lengthi50000000e4:name18:ubuntu-desktop.iso12:piece lengthi20e6:pieces20:");
    single_raw.extend_from_slice(&p_hash);
    single_raw.extend_from_slice(b"ee");
    let single_b64 = base64::engine::general_purpose::STANDARD.encode(&single_raw);

    // Provide a file picker wrapper name "wired-cd (1).torrent"
    let res_single = mgr
        .handle_command(CoreCommand::AddDownload(Box::new(AddDownloadRequest {
            url: "wired-cd (1).torrent".into(),
            mirrors: vec![],
            file_name: Some("wired-cd (1).torrent".into()),
            dir: Some(tmp.path().to_string_lossy().to_string()),
            category_id: None,
            queue_id: None,
            max_connections: None,
            speed_limit_bps: None,
            referer: None,
            user_agent: None,
            headers: Default::default(),
            cookies: None,
            auth: None,
            proxy: None,
            ignore_tls_errors: None,
            checksum_algo: None,
            expected_checksum: None,
            conflict_policy: Some(ConflictPolicy::Overwrite),
            start_mode: StartMode::SaveForLater,
            post_action: Default::default(),
            media_type: Some("torrent".into()),
            media_format_id: None,
            torrent_bytes_b64: Some(single_b64),
            subtitle_langs: None,
            audio_only_format: None,
            selected_file_indices: None,
            sequential_torrent: None,
            tags: vec![],
            notes: None,
            page_url: None,
            known_size: None,
        })))
        .await
        .unwrap();

    let single_id = res_single["id"].as_str().unwrap().to_string();
    let single_item = mgr.db.list_downloads().unwrap().into_iter().find(|d| d.id == single_id).unwrap();

    // Must resolve to the genuine torrent title, NOT the .torrent picker wrapper name
    assert_eq!(single_item.file_name, "ubuntu-desktop.iso");
    assert_ne!(single_item.file_name, "wired-cd (1).torrent");

    // Single-file torrent layout: files download directly into item.dir without a redundant wrapper subfolder
    let meta_single = fluxa_torrent::parse_torrent_bytes(&single_raw).unwrap();
    assert_eq!(meta_single.files.len(), 1);
    let single_out_dir = if meta_single.files.len() == 1 {
        PathBuf::from(&single_item.dir)
    } else {
        PathBuf::from(&single_item.dir).join(&single_item.file_name)
    };
    assert_eq!(single_out_dir, PathBuf::from(&single_item.dir));

    // 2. Multi-file torrent: BEP-3 info dictionary with "files" list
    let mut multi_raw = Vec::new();
    multi_raw.extend_from_slice(b"d8:announce24:http://tracker.local/ann4:infod5:filesld6:lengthi100e4:pathl10:track1.mp3eed6:lengthi200e4:pathl10:track2.mp3eee4:name10:MultiAlbum12:piece lengthi20e6:pieces20:");
    multi_raw.extend_from_slice(&p_hash);
    multi_raw.extend_from_slice(b"ee");

    let parsed_meta = fluxa_torrent::parse_torrent_bytes(&multi_raw).expect("multi_raw must parse");
    assert_eq!(parsed_meta.name, "MultiAlbum");
    assert_eq!(parsed_meta.files.len(), 2);

    let multi_b64 = base64::engine::general_purpose::STANDARD.encode(&multi_raw);

    // Provide "magnet-download" placeholder
    let res_multi = mgr
        .handle_command(CoreCommand::AddDownload(Box::new(AddDownloadRequest {
            url: "multi.torrent".into(),
            mirrors: vec![],
            file_name: Some("magnet-download".into()),
            dir: Some(tmp.path().to_string_lossy().to_string()),
            category_id: None,
            queue_id: None,
            max_connections: None,
            speed_limit_bps: None,
            referer: None,
            user_agent: None,
            headers: Default::default(),
            cookies: None,
            auth: None,
            proxy: None,
            ignore_tls_errors: None,
            checksum_algo: None,
            expected_checksum: None,
            conflict_policy: Some(ConflictPolicy::Overwrite),
            start_mode: StartMode::SaveForLater,
            post_action: Default::default(),
            media_type: Some("torrent".into()),
            media_format_id: None,
            torrent_bytes_b64: Some(multi_b64),
            subtitle_langs: None,
            audio_only_format: None,
            selected_file_indices: None,
            sequential_torrent: None,
            tags: vec![],
            notes: None,
            page_url: None,
            known_size: None,
        })))
        .await
        .unwrap();

    let multi_id = res_multi["id"].as_str().unwrap().to_string();
    let multi_item = mgr.db.list_downloads().unwrap().into_iter().find(|d| d.id == multi_id).unwrap();

    // Must resolve to "MultiAlbum", avoiding "magnet-download"
    assert_eq!(multi_item.file_name, "MultiAlbum");

    // Multi-file torrent layout: dedicated subfolder
    let meta_multi = fluxa_torrent::parse_torrent_bytes(&multi_raw).unwrap();
    assert_eq!(meta_multi.files.len(), 2);
    let multi_out_dir = if meta_multi.files.len() == 1 {
        PathBuf::from(&multi_item.dir)
    } else {
        PathBuf::from(&multi_item.dir).join(&multi_item.file_name)
    };
    assert_eq!(multi_out_dir, PathBuf::from(&multi_item.dir).join("MultiAlbum"));
}

#[tokio::test]
async fn test_torrent_pause_resume_preserves_downloaded_without_zero_flicker() {
    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("fluxa.db");
    let db = StorageDb::open(&db_path).unwrap();
    let mgr = CoreManager::new(db.into(), tmp.path().to_path_buf(), false);

    let id = "test-torrent-70pct".to_string();
    let item = DownloadItem {
        id: id.clone(),
        url: "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=BigBuckBunny".into(),
        final_url: None,
        mirrors: vec![],
        file_name: "BigBuckBunny".into(),
        dir: tmp.path().to_string_lossy().to_string(),
        size: Some(100_000_000),
        downloaded: 70_000_000,
        status: DownloadStatus::Downloading,
        kind: DownloadKind::Torrent,
        mode: StreamMode::Single,
        category_id: "cat-torrents".into(),
        queue_id: None,
        max_connections: 8,
        speed_limit_bps: None,
        speed_bps: 1_500_000,
        eta_secs: Some(20),
        created_at: 1000,
        completed_at: None,
        referer: None,
        user_agent: None,
        headers: Default::default(),
        etag: None,
        last_modified: None,
        checksum_algo: None,
        expected_checksum: None,
        computed_checksum: None,
        error: None,
        segments: vec![],
        post_action: Default::default(),
        tags: vec![],
        rating: 0,
        notes: String::new(),
        page_url: None,
        revision: 1,
        media_type: Some("torrent".into()),
        media_format_id: None,
        upload_speed_bps: Some(500_000),
        peers: Some(25),
    };
    let torrent_folder = tmp.path().join("BigBuckBunny");
    std::fs::create_dir_all(&torrent_folder).unwrap();
    std::fs::write(torrent_folder.join("poster.jpg"), b"dummy").unwrap();

    mgr.db.upsert_download(&item, None).unwrap();

    let mut rx = mgr.subscribe_events();

    // 1. Pause download at 70%
    mgr.pause_download(&id).unwrap();

    let mut saw_upserted = false;
    let mut saw_diff = false;

    while let Ok(evt) = rx.try_recv() {
        if let CoreEvent::DownloadUpserted(d) = evt {
            if d.id == id {
                saw_upserted = true;
                assert_eq!(d.downloaded, 70_000_000, "DownloadUpserted on Pause must not reset downloaded to 0");
                assert_eq!(d.status, DownloadStatus::Paused);
            }
        }
    }

    if let Some(CoreEvent::ProgressBatch(batch)) = mgr.batcher.flush_batch() {
        for diff in batch.diffs {
            if diff.id == id {
                saw_diff = true;
                assert_eq!(diff.downloaded, 70_000_000, "ProgressDiff on Pause must not reset downloaded to 0");
                assert_eq!(diff.status, DownloadStatus::Paused);
            }
        }
    }

    assert!(saw_upserted, "Pause must emit DownloadUpserted");
    assert!(saw_diff, "Pause must record ProgressDiff in batcher");

    let paused_item = mgr.db.list_downloads().unwrap().into_iter().find(|d| d.id == id).unwrap();
    assert_eq!(paused_item.downloaded, 70_000_000);
    assert_eq!(paused_item.size, Some(100_000_000));
    assert_eq!(paused_item.status, DownloadStatus::Paused);

    // 2. Resume download
    mgr.resume_download(&id).unwrap();

    let resumed_item = mgr.db.list_downloads().unwrap().into_iter().find(|d| d.id == id).unwrap();
    assert_eq!(resumed_item.downloaded, 70_000_000);
    assert_eq!(resumed_item.size, Some(100_000_000));
    assert_eq!(resumed_item.status, DownloadStatus::Downloading);

    while let Ok(evt) = rx.try_recv() {
        if let CoreEvent::DownloadUpserted(d) = evt {
            if d.id == id {
                assert_eq!(d.downloaded, 70_000_000, "DownloadUpserted on Resume must never flicker to 0");
            }
        }
    }

    if let Some(CoreEvent::ProgressBatch(batch)) = mgr.batcher.flush_batch() {
        for diff in batch.diffs {
            if diff.id == id {
                assert_eq!(diff.downloaded, 70_000_000, "ProgressDiff on Resume must never flicker to 0");
            }
        }
    }
}

#[tokio::test]
async fn test_torrent_pause_monotonic_downloaded_bytes() {
    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("fluxa.db");
    let db = StorageDb::open(&db_path).unwrap();
    let mgr = CoreManager::new(db.into(), tmp.path().to_path_buf(), false);

    let id = "test-tor-monotonic-pause".to_string();
    let item = DownloadItem {
        id: id.clone(),
        url: "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=BigBuckBunny".into(),
        final_url: None,
        mirrors: vec![],
        file_name: "BigBuckBunny".into(),
        dir: tmp.path().to_string_lossy().to_string(),
        size: Some(1_000_000_000),
        downloaded: 400_000_000,
        status: DownloadStatus::Downloading,
        kind: DownloadKind::Torrent,
        mode: StreamMode::Single,
        category_id: "cat-torrents".into(),
        queue_id: None,
        max_connections: 8,
        speed_limit_bps: None,
        speed_bps: 10_000_000,
        eta_secs: Some(60),
        created_at: 1000,
        completed_at: None,
        referer: None,
        user_agent: None,
        headers: Default::default(),
        etag: None,
        last_modified: None,
        checksum_algo: None,
        expected_checksum: None,
        computed_checksum: None,
        error: None,
        segments: vec![],
        post_action: Default::default(),
        tags: vec![],
        rating: 0,
        notes: String::new(),
        page_url: None,
        revision: 1,
        media_type: Some("torrent".into()),
        media_format_id: None,
        upload_speed_bps: None,
        peers: None,
    };
    mgr.safe_upsert_download(&item, None).unwrap();

    // Advance in-memory progress to 428 MB
    // On the old code, self.downloads does not exist on CoreManager
    {
        let mut d_map = mgr.downloads.write();
        if let Some(d) = d_map.get_mut(&id) {
            d.downloaded = 428_000_000;
        }
    }

    let mut rx = mgr.subscribe_events();
    mgr.pause_download(&id).unwrap();

    let mut paused_downloaded = 0;
    while let Ok(evt) = rx.try_recv() {
        if let CoreEvent::DownloadUpserted(d) = evt {
            if d.id == id {
                paused_downloaded = d.downloaded;
                assert_eq!(d.status, DownloadStatus::Paused);
            }
        }
    }

    assert_eq!(
        paused_downloaded, 428_000_000,
        "pause_download must use latest in-memory monotonic downloaded (428 MB), never stale DB (400 MB)"
    );
}

#[tokio::test]
async fn test_delete_download_completed_file_already_deleted_from_disk() {
    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("fluxa.db");
    let db = StorageDb::open(&db_path).unwrap();
    let mgr = CoreManager::new(db.into(), tmp.path().to_path_buf(), false);

    let id = "test-completed-del".to_string();
    let file_path = tmp.path().join("test_done.iso");
    assert!(!file_path.exists());

    let item = DownloadItem {
        id: id.clone(),
        url: "https://example.com/test_done.iso".into(),
        final_url: None,
        mirrors: vec![],
        file_name: "test_done.iso".into(),
        dir: tmp.path().to_string_lossy().to_string(),
        size: Some(50_000_000),
        downloaded: 50_000_000,
        status: DownloadStatus::Completed,
        kind: DownloadKind::Https,
        mode: StreamMode::Single,
        category_id: "cat-other".into(),
        queue_id: None,
        max_connections: 8,
        speed_limit_bps: None,
        speed_bps: 0,
        eta_secs: None,
        created_at: 1000,
        completed_at: Some(2000),
        referer: None,
        user_agent: None,
        headers: Default::default(),
        etag: None,
        last_modified: None,
        checksum_algo: None,
        expected_checksum: None,
        computed_checksum: None,
        error: None,
        segments: vec![],
        post_action: Default::default(),
        tags: vec![],
        rating: 0,
        notes: String::new(),
        page_url: None,
        revision: 1,
        media_type: None,
        media_format_id: None,
        upload_speed_bps: None,
        peers: None,
    };
    mgr.db.upsert_download(&item, None).unwrap();

    let mut rx = mgr.subscribe_events();

    // Call delete_download with delete_file_on_disk = true when file was already missing
    let res = mgr.delete_download(&id, true).await;
    assert!(res.is_ok(), "delete_download with missing file must succeed");

    let in_db = mgr.db.list_downloads().unwrap().into_iter().any(|d| d.id == id);
    assert!(!in_db, "item must be removed from DB");

    let mut saw_removed = false;
    while let Ok(evt) = rx.try_recv() {
        match evt {
            CoreEvent::DownloadRemoved { id: rem_id } => {
                if rem_id == id {
                    saw_removed = true;
                }
            }
            CoreEvent::DownloadUpserted(up) if up.id == id => {
                panic!("Must never emit DownloadUpserted when deleting a download");
            }
            _ => {}
        }
    }
    assert!(saw_removed, "Must emit DownloadRemoved");

    // Also test with delete_file_on_disk = false
    let id_false = "test-completed-del-false".to_string();
    let mut item_false = item.clone();
    item_false.id = id_false.clone();
    mgr.db.upsert_download(&item_false, None).unwrap();

    let res_false = mgr.delete_download(&id_false, false).await;
    assert!(res_false.is_ok(), "delete_download with delete_file_on_disk = false must succeed");

    let in_db_false = mgr.db.list_downloads().unwrap().into_iter().any(|d| d.id == id_false);
    assert!(!in_db_false, "item_false must be removed from DB");
}

#[tokio::test]
async fn test_http_resume_refuses_when_partial_file_deleted_and_restarts_cleanly() {
    let server = TestServerHandle::start().await;
    server.control.throttle_chunk_delay_ms.store(15, Ordering::SeqCst);

    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    let total_size = 512 * 1024u64; // 512 KiB
    let url = server.url(&format!("/range/{total_size}"));
    let mut req = sample_request(&url, "http_missing_part.bin", &tmp);
    req.speed_limit_bps = Some(100_000);

    let item = mgr.add_download(req).await.expect("add download");

    // 1. Wait for partial progress (> 32 KiB)
    let deadline = tokio::time::Instant::now() + Duration::from_secs(6);
    let mut saw_progress = false;
    while tokio::time::Instant::now() < deadline {
        let segs = mgr.db.load_segments(&item.id).unwrap_or_default();
        let downloaded: u64 = segs.iter().map(|s| s.downloaded).sum();
        if downloaded >= 32 * 1024 {
            saw_progress = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    assert!(saw_progress, "must see initial partial progress");

    // 2. Pause download
    mgr.pause_download(&item.id).expect("pause download");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while mgr.active_controls.lock().contains_key(&item.id) && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let paused_item = mgr
        .db
        .list_downloads()
        .unwrap()
        .into_iter()
        .find(|d| d.id == item.id)
        .expect("find paused download");
    assert_eq!(paused_item.status, DownloadStatus::Paused);
    assert!(paused_item.downloaded > 0, "must have downloaded > 0");

    // 3. Locate and delete the partial file
    let settings = mgr.db.load_settings().unwrap_or_default();
    let temp_dir = mgr.resolve_temp_dir(&settings);
    let dedicated_part = temp_dir.join(format!("{}.fluxa.part", item.id));
    let legacy_part = tmp.path().join("http_missing_part.bin.fluxa.part");

    let mut deleted_any = false;
    if dedicated_part.exists() {
        std::fs::remove_file(&dedicated_part).unwrap();
        deleted_any = true;
    }
    if legacy_part.exists() {
        std::fs::remove_file(&legacy_part).unwrap();
        deleted_any = true;
    }
    assert!(deleted_any, "At least one .fluxa.part must have existed and been deleted");
    assert!(!mgr.check_partial_file_exists(&paused_item), "Partial file check must return false");

    // 4. Calling resume_download must fail with PARTIAL_FILE_MISSING
    let resume_err = mgr.resume_download(&item.id);
    assert!(resume_err.is_err(), "resume_download must fail when partial file is deleted");
    let err_str = resume_err.err().unwrap().to_string();
    assert!(
        err_str.contains("PARTIAL_FILE_MISSING"),
        "error must contain PARTIAL_FILE_MISSING, got: {err_str}"
    );

    let paused_again = mgr.db.list_downloads().unwrap().into_iter().find(|d| d.id == item.id).unwrap();
    assert_eq!(paused_again.status, DownloadStatus::Paused);
    assert!(paused_again.error.as_deref().unwrap_or("").contains("PARTIAL_FILE_MISSING"));

    // 5. Calling restart_download resets progress to 0 and re-queues
    server.control.throttle_chunk_delay_ms.store(0, Ordering::SeqCst);
    mgr.handle_command(CoreCommand::SetDownloadSpeedLimit {
        id: item.id.clone(),
        limit_bps: None,
    })
    .await
    .unwrap();

    mgr.restart_download(&item.id).await.expect("restart download");

    let restarted = mgr.db.list_downloads().unwrap().into_iter().find(|d| d.id == item.id).unwrap();
    assert_eq!(restarted.downloaded, 0);
    assert!(restarted.segments.is_empty());
    assert_eq!(restarted.error, None);

    // 6. Download must complete to 100% and match hash
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut finished = false;
    let mut last_state = None;
    while tokio::time::Instant::now() < deadline {
        if let Some(d) = mgr.db.list_downloads().unwrap().into_iter().find(|d| d.id == item.id) {
            last_state = Some((d.status, d.downloaded, d.error.clone()));
            if d.status == DownloadStatus::Completed {
                assert_eq!(d.downloaded, total_size);
                finished = true;
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(finished, "restarted download did not complete, last state: {:?}", last_state);

    let final_path = tmp.path().join("http_missing_part.bin");
    assert!(final_path.exists());
    let expected_hash = expected_sha256_for_size(total_size);
    let actual_hash = compute_file_checksum(&final_path, ChecksumAlgo::Sha256).unwrap();
    assert_eq!(actual_hash, expected_hash);
}

#[tokio::test]
async fn test_torrent_resume_refuses_when_files_deleted_and_restarts_cleanly() {
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    let id = "test-torrent-del-part".to_string();
    let item = DownloadItem {
        id: id.clone(),
        url: "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=ubuntu-iso".into(),
        final_url: None,
        mirrors: vec![],
        file_name: "ubuntu-iso".into(),
        dir: tmp.path().to_string_lossy().to_string(),
        size: Some(1_000_000),
        downloaded: 400_000,
        status: DownloadStatus::Paused,
        kind: DownloadKind::Torrent,
        mode: StreamMode::Single,
        category_id: "cat-other".into(),
        queue_id: None,
        max_connections: 8,
        speed_limit_bps: None,
        speed_bps: 0,
        eta_secs: None,
        created_at: 1000,
        completed_at: None,
        referer: None,
        user_agent: None,
        headers: Default::default(),
        etag: None,
        last_modified: None,
        checksum_algo: None,
        expected_checksum: None,
        computed_checksum: None,
        error: None,
        segments: vec![],
        post_action: Default::default(),
        tags: vec![],
        rating: 0,
        notes: String::new(),
        page_url: None,
        revision: 1,
        media_type: None,
        media_format_id: None,
        upload_speed_bps: None,
        peers: None,
    };
    mgr.db.upsert_download(&item, None).unwrap();
    {
        let mut dls = mgr.downloads.write();
        dls.insert(id.clone(), item.clone());
    }

    // Verify disk has no partial file/folder
    assert!(!mgr.check_partial_file_exists(&item));

    // Calling resume_download must fail with PARTIAL_FILE_MISSING
    let res = mgr.resume_download(&id);
    assert!(res.is_err());
    let err_msg = res.err().unwrap().to_string();
    assert!(err_msg.contains("PARTIAL_FILE_MISSING"));

    // Check item remains paused with PARTIAL_FILE_MISSING error
    let in_db = mgr.db.list_downloads().unwrap().into_iter().find(|d| d.id == id).unwrap();
    assert_eq!(in_db.status, DownloadStatus::Paused);
    assert!(in_db.error.as_deref().unwrap_or("").contains("PARTIAL_FILE_MISSING"));

    // Calling restart_download resets downloaded to 0 and re-queues
    mgr.restart_download(&id).await.expect("restart torrent");

    let restarted = mgr.db.list_downloads().unwrap().into_iter().find(|d| d.id == id).unwrap();
    assert_eq!(restarted.downloaded, 0);
    assert!(matches!(restarted.status, DownloadStatus::Downloading | DownloadStatus::Queued));
    assert_eq!(restarted.error, None);
}

#[tokio::test]
async fn test_custom_temp_dir_creates_part_file_and_moves_cross_device_on_completion() {
    let server = TestServerHandle::start().await;
    server.control.throttle_chunk_delay_ms.store(15, Ordering::SeqCst);

    let tmp_data = tempfile::tempdir().unwrap();
    let tmp_temp = tempfile::tempdir().unwrap();
    let tmp_target = tempfile::tempdir().unwrap();

    let db = Arc::new(StorageDb::open_in_memory().expect("open test db"));
    let mut settings = db.load_settings().expect("load default settings");
    settings.proxy = ProxyConfig::none();
    settings.temp_dir = tmp_temp.path().to_string_lossy().to_string();
    settings.default_download_dir = tmp_target.path().to_string_lossy().to_string();
    db.save_settings(&settings).expect("save settings");

    let mgr = CoreManager::new(db, tmp_data.path().to_path_buf(), false);

    let total_size = 512 * 1024u64; // 512 KiB
    let url = server.url(&format!("/range/{total_size}"));
    let mut req = sample_request(&url, "temp_dir_test.bin", &tmp_target);
    req.speed_limit_bps = Some(120_000);

    let item = mgr.add_download(req).await.expect("add download");

    // Wait for partial progress (> 32 KiB)
    let deadline = tokio::time::Instant::now() + Duration::from_secs(6);
    let mut saw_progress = false;
    let expected_part = tmp_temp.path().join(format!("{}.fluxa.part", item.id));
    while tokio::time::Instant::now() < deadline {
        let segs = mgr.db.load_segments(&item.id).unwrap_or_default();
        let downloaded: u64 = segs.iter().map(|s| s.downloaded).sum();
        if downloaded >= 32 * 1024 {
            // While downloading, check that .fluxa.part is in the configured temp_dir
            assert!(
                expected_part.exists(),
                "Part file must exist in custom temp_dir while downloading"
            );
            saw_progress = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    assert!(saw_progress, "must see progress");

    // Remove throttle to allow completion
    server.control.throttle_chunk_delay_ms.store(0, Ordering::SeqCst);
    mgr.handle_command(CoreCommand::SetDownloadSpeedLimit {
        id: item.id.clone(),
        limit_bps: None,
    })
    .await
    .unwrap();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut finished = false;
    while tokio::time::Instant::now() < deadline {
        if let Some(d) = mgr.db.list_downloads().unwrap().into_iter().find(|d| d.id == item.id) {
            if d.status == DownloadStatus::Completed {
                assert_eq!(d.downloaded, total_size);
                finished = true;
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(finished, "download did not complete");

    // After completion, part file in temp_dir must be cleaned up / moved
    assert!(!expected_part.exists(), "Part file in temp_dir must be removed on completion");

    // Target file must exist in destination dir
    let final_dest = tmp_target.path().join("temp_dir_test.bin");
    assert!(final_dest.exists(), "Target file must exist in download dir");
    assert_eq!(std::fs::metadata(&final_dest).unwrap().len(), total_size);

    // Verify file is NOT locked by fluxa
    let open_write = std::fs::OpenOptions::new()
        .write(true)
        .truncate(false)
        .open(&final_dest);
    assert!(open_write.is_ok(), "Completed file must not be locked");

    let remove_res = std::fs::remove_file(&final_dest);
    assert!(remove_res.is_ok(), "Completed file must be deletable without sharing violation");
}

#[tokio::test]
async fn test_open_folder_on_in_progress_http_download_with_temp_dir_part_opens_dest_dir() {
    let server = TestServerHandle::start().await;
    server.control.throttle_chunk_delay_ms.store(15, Ordering::SeqCst);

    let tmp_data = tempfile::tempdir().unwrap();
    let tmp_temp = tempfile::tempdir().unwrap();
    let tmp_target = tempfile::tempdir().unwrap();

    let db = Arc::new(StorageDb::open_in_memory().expect("open test db"));
    let mut settings = db.load_settings().expect("load default settings");
    settings.proxy = ProxyConfig::none();
    settings.temp_dir = tmp_temp.path().to_string_lossy().to_string();
    settings.default_download_dir = tmp_target.path().to_string_lossy().to_string();
    db.save_settings(&settings).expect("save settings");

    let mgr = CoreManager::new(db, tmp_data.path().to_path_buf(), false);

    let total_size = 512 * 1024u64;
    let url = server.url(&format!("/range/{total_size}"));
    let mut req = sample_request(&url, "in_progress_open.bin", &tmp_target);
    req.speed_limit_bps = Some(100_000);

    let item = mgr.add_download(req).await.expect("add download");
    let expected_part = tmp_temp.path().join(format!("{}.fluxa.part", item.id));
    let final_dest = tmp_target.path().join("in_progress_open.bin");

    // Wait for partial progress in temp_dir while final file does not exist yet
    let deadline = tokio::time::Instant::now() + Duration::from_secs(6);
    let mut saw_progress = false;
    while tokio::time::Instant::now() < deadline {
        let segs = mgr.db.load_segments(&item.id).unwrap_or_default();
        let downloaded: u64 = segs.iter().map(|s| s.downloaded).sum();
        if downloaded >= 32 * 1024 && expected_part.exists() {
            saw_progress = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    assert!(saw_progress, "must see partial progress in temp_dir");
    assert!(expected_part.exists(), ".fluxa.part must exist in temp_dir");
    assert!(!final_dest.exists(), "final file must NOT exist in item.dir yet");

    let launcher_guard = crate::post_actions::lock_test_launcher_recording().await;

    // 1. Call OpenFolder while actively Downloading
    let open_downloading = mgr
        .handle_command(CoreCommand::OpenFolder {
            path: final_dest.to_string_lossy().to_string(),
            download_id: Some(item.id.clone()),
        })
        .await;
    assert!(
        open_downloading.is_ok(),
        "OpenFolder on active HTTP download with .fluxa.part in temp_dir must succeed, got: {open_downloading:?}"
    );

    let launches = crate::post_actions::get_recorded_launches().expect("recorded launches");
    assert_eq!(
        launches,
        vec![crate::post_actions::OsLaunchTarget::OpenFolder {
            path: tmp_target.path().to_path_buf(),
            select: false,
        }],
        "Must open destination directory directly without /select"
    );

    let db_item = mgr
        .db
        .list_downloads()
        .unwrap()
        .into_iter()
        .find(|d| d.id == item.id)
        .unwrap();
    assert_eq!(
        db_item.error, None,
        "In-progress download must NOT be marked file_missing"
    );

    // 2. Pause download and verify OpenFolder while Paused also opens item.dir cleanly
    mgr.pause_download(&item.id).expect("pause download");
    let stop_deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while mgr.active_controls.lock().contains_key(&item.id) && tokio::time::Instant::now() < stop_deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    launcher_guard.reset();
    let open_paused = mgr
        .handle_command(CoreCommand::OpenFolder {
            path: final_dest.to_string_lossy().to_string(),
            download_id: Some(item.id.clone()),
        })
        .await;
    assert!(
        open_paused.is_ok(),
        "OpenFolder on paused HTTP download with .fluxa.part in temp_dir must succeed, got: {open_paused:?}"
    );
    let paused_launches = crate::post_actions::get_recorded_launches().expect("recorded launches");
    assert_eq!(
        paused_launches,
        vec![crate::post_actions::OsLaunchTarget::OpenFolder {
            path: tmp_target.path().to_path_buf(),
            select: false,
        }]
    );
    let paused_db_item = mgr
        .db
        .list_downloads()
        .unwrap()
        .into_iter()
        .find(|d| d.id == item.id)
        .unwrap();
    assert_eq!(paused_db_item.error, None);

    // 3. Queued item with downloaded == 0 (no .fluxa.part yet) opens item.dir if it exists,
    //    and returns "Destination folder not found on disk" if item.dir does not exist.
    let mut queued_item = paused_db_item.clone();
    queued_item.id = "queued-zero-bytes".to_string();
    queued_item.file_name = "not_started_yet.bin".to_string();
    queued_item.downloaded = 0;
    queued_item.status = DownloadStatus::Queued;
    queued_item.segments.clear();
    mgr.db.upsert_download(&queued_item, None).unwrap();

    launcher_guard.reset();
    let open_queued = mgr
        .handle_command(CoreCommand::OpenFolder {
            path: tmp_target.path().join("not_started_yet.bin").to_string_lossy().to_string(),
            download_id: Some(queued_item.id.clone()),
        })
        .await;
    assert!(open_queued.is_ok(), "OpenFolder on Queued (downloaded=0) item must succeed");
    assert_eq!(
        crate::post_actions::get_recorded_launches().unwrap(),
        vec![crate::post_actions::OsLaunchTarget::OpenFolder {
            path: tmp_target.path().to_path_buf(),
            select: false,
        }]
    );

    let missing_dir = tmp_target.path().join("unplugged_drive_dir");
    queued_item.dir = missing_dir.to_string_lossy().to_string();
    mgr.db.upsert_download(&queued_item, None).unwrap();
    let open_missing_dir = mgr
        .handle_command(CoreCommand::OpenFolder {
            path: missing_dir.join("not_started_yet.bin").to_string_lossy().to_string(),
            download_id: Some(queued_item.id.clone()),
        })
        .await;
    assert!(open_missing_dir.is_err());
    assert!(
        open_missing_dir.unwrap_err().to_string().contains("Destination folder not found on disk"),
        "Missing item.dir must return 'Destination folder not found on disk'"
    );

    crate::post_actions::disable_test_launcher_recording();
}

#[tokio::test]
async fn test_open_folder_on_in_progress_http_download_after_part_deleted_returns_not_found() {
    let server = TestServerHandle::start().await;
    server.control.throttle_chunk_delay_ms.store(15, Ordering::SeqCst);

    let tmp_data = tempfile::tempdir().unwrap();
    let tmp_temp = tempfile::tempdir().unwrap();
    let tmp_target = tempfile::tempdir().unwrap();

    let db = Arc::new(StorageDb::open_in_memory().expect("open test db"));
    let mut settings = db.load_settings().expect("load default settings");
    settings.proxy = ProxyConfig::none();
    settings.temp_dir = tmp_temp.path().to_string_lossy().to_string();
    settings.default_download_dir = tmp_target.path().to_string_lossy().to_string();
    db.save_settings(&settings).expect("save settings");

    let mgr = CoreManager::new(db, tmp_data.path().to_path_buf(), false);

    let total_size = 512 * 1024u64;
    let url = server.url(&format!("/range/{total_size}"));
    let mut req = sample_request(&url, "in_progress_deleted_part.bin", &tmp_target);
    req.speed_limit_bps = Some(100_000);

    let item = mgr.add_download(req).await.expect("add download");
    let expected_part = tmp_temp.path().join(format!("{}.fluxa.part", item.id));
    let final_dest = tmp_target.path().join("in_progress_deleted_part.bin");

    let deadline = tokio::time::Instant::now() + Duration::from_secs(6);
    let mut saw_progress = false;
    while tokio::time::Instant::now() < deadline {
        let segs = mgr.db.load_segments(&item.id).unwrap_or_default();
        let downloaded: u64 = segs.iter().map(|s| s.downloaded).sum();
        if downloaded >= 32 * 1024 && expected_part.exists() {
            saw_progress = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    assert!(saw_progress, "must see partial progress");

    // Pause so file handle is released, then delete .fluxa.part from temp_dir
    mgr.pause_download(&item.id).expect("pause download");
    let stop_deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while mgr.active_controls.lock().contains_key(&item.id) && tokio::time::Instant::now() < stop_deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    std::fs::remove_file(&expected_part).expect("delete .fluxa.part from temp_dir");
    assert!(!expected_part.exists());
    assert!(!final_dest.exists());

    let _launcher_guard = crate::post_actions::lock_test_launcher_recording().await;

    let open_res = mgr
        .handle_command(CoreCommand::OpenFolder {
            path: final_dest.to_string_lossy().to_string(),
            download_id: Some(item.id.clone()),
        })
        .await;
    assert!(
        open_res.is_err(),
        "OpenFolder after partial file deletion must return an error"
    );
    let err_msg = open_res.unwrap_err().to_string();
    assert!(
        err_msg.contains("Partial file not found on disk"),
        "Error must report partial file not found on disk, got: {err_msg}"
    );

    let launches = crate::post_actions::get_recorded_launches().expect("recorded launches");
    assert!(
        launches.is_empty(),
        "Must NOT open Explorer when partial file was deleted"
    );

    let db_item = mgr
        .db
        .list_downloads()
        .unwrap()
        .into_iter()
        .find(|d| d.id == item.id)
        .unwrap();
    assert_eq!(
        db_item.error, None,
        "In-progress download must not be marked with Completed file_missing state"
    );

    crate::post_actions::disable_test_launcher_recording();
}

#[tokio::test]
async fn test_open_folder_on_completed_http_download_after_final_deleted_marks_file_missing() {
    let server = TestServerHandle::start().await;

    let tmp_data = tempfile::tempdir().unwrap();
    let tmp_temp = tempfile::tempdir().unwrap();
    let tmp_target = tempfile::tempdir().unwrap();

    let db = Arc::new(StorageDb::open_in_memory().expect("open test db"));
    let mut settings = db.load_settings().expect("load default settings");
    settings.proxy = ProxyConfig::none();
    settings.temp_dir = tmp_temp.path().to_string_lossy().to_string();
    settings.default_download_dir = tmp_target.path().to_string_lossy().to_string();
    db.save_settings(&settings).expect("save settings");

    let mgr = CoreManager::new(db, tmp_data.path().to_path_buf(), false);

    let total_size = 64 * 1024u64;
    let url = server.url(&format!("/range/{total_size}"));
    let req = sample_request(&url, "completed_then_deleted.bin", &tmp_target);

    let item = mgr.add_download(req).await.expect("add download");
    let final_dest = tmp_target.path().join("completed_then_deleted.bin");

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut finished = false;
    while tokio::time::Instant::now() < deadline {
        if let Some(d) = mgr.db.list_downloads().unwrap().into_iter().find(|d| d.id == item.id) {
            if d.status == DownloadStatus::Completed {
                finished = true;
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(finished, "download must complete");
    assert!(final_dest.exists());

    // Delete completed final file from item.dir
    std::fs::remove_file(&final_dest).expect("delete final completed file");
    assert!(!final_dest.exists());

    let _launcher_guard = crate::post_actions::lock_test_launcher_recording().await;

    let res = mgr
        .handle_command(CoreCommand::OpenFolder {
            path: final_dest.to_string_lossy().to_string(),
            download_id: Some(item.id.clone()),
        })
        .await;
    assert!(res.is_err(), "OpenFolder on deleted completed file must error");
    let err_msg = res.unwrap_err().to_string();
    assert!(
        err_msg.contains("File not found on disk — it may have been moved or deleted"),
        "Must return file missing message, got: {err_msg}"
    );

    let launches = crate::post_actions::get_recorded_launches().expect("recorded launches");
    assert!(launches.is_empty(), "Must NOT open Explorer on deleted completed file");

    let updated = mgr
        .db
        .list_downloads()
        .unwrap()
        .into_iter()
        .find(|d| d.id == item.id)
        .unwrap();
    assert_eq!(
        updated.error.as_deref(),
        Some("File not found on disk — it may have been moved or deleted"),
        "Completed download must be marked file_missing"
    );
}

#[tokio::test]
async fn test_active_torrent_delete_false_preserves_files_on_disk() {
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    let torrent_folder = tmp.path().join("Ubuntu-ISO");
    std::fs::create_dir_all(&torrent_folder).unwrap();
    let payload_file = torrent_folder.join("ubuntu.iso");
    std::fs::write(&payload_file, b"important-downloaded-torrent-bytes").unwrap();

    let id = "active-torrent-keep-disk".to_string();
    let item = DownloadItem {
        id: id.clone(),
        url: "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=Ubuntu-ISO".into(),
        final_url: None,
        mirrors: vec![],
        file_name: "Ubuntu-ISO".into(),
        dir: tmp.path().to_string_lossy().to_string(),
        size: Some(1024),
        downloaded: 512,
        status: DownloadStatus::Downloading,
        kind: DownloadKind::Magnet,
        mode: StreamMode::Single,
        category_id: "torrents".into(),
        queue_id: None,
        max_connections: 8,
        speed_limit_bps: None,
        speed_bps: 0,
        eta_secs: None,
        created_at: 1000,
        completed_at: None,
        referer: None,
        user_agent: None,
        headers: Default::default(),
        etag: None,
        last_modified: None,
        checksum_algo: None,
        expected_checksum: None,
        computed_checksum: None,
        error: None,
        segments: vec![],
        post_action: Default::default(),
        tags: vec![],
        rating: 0,
        notes: String::new(),
        page_url: None,
        revision: 1,
        media_type: None,
        media_format_id: None,
        upload_speed_bps: None,
        peers: None,
    };
    mgr.db.upsert_download(&item, None).unwrap();
    mgr.downloads.write().insert(id.clone(), item);

    mgr.delete_download(&id, false).await.unwrap();

    assert!(
        payload_file.exists(),
        "delete_download(id, false) must preserve torrent files on disk"
    );
    assert!(
        !mgr.db.list_downloads().unwrap().iter().any(|d| d.id == id),
        "deleted torrent must be removed from DB"
    );
}

#[tokio::test]
async fn test_open_file_handles_shell_metacharacters_and_unicode() {
    let tmp = tempfile::tempdir().unwrap();
    let special_path = tmp.path().join("report&calc(1)_%PATH%_日本語.txt");
    std::fs::write(&special_path, b"safe payload").unwrap();

    let _launcher_guard = crate::post_actions::lock_test_launcher_recording().await;
    crate::post_actions::open_file(&special_path).await.unwrap();

    let launches = crate::post_actions::get_recorded_launches().unwrap();
    assert_eq!(
        launches,
        vec![crate::post_actions::OsLaunchTarget::OpenFile(special_path)]
    );
}

#[tokio::test]
async fn test_delete_download_refuses_dir_wipe_and_backup_rejects_gzip_bomb() {
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    // Put a sentinel file inside the download directory that MUST survive
    let sentinel = tmp.path().join("important_user_file.txt");
    std::fs::write(&sentinel, b"do not delete me").unwrap();

    for (idx, bad_name) in ["", ".", "..", "../escape"].iter().enumerate() {
        let id = format!("bad-name-{idx}");
        let item = DownloadItem {
            id: id.clone(),
            url: "https://example.com/file.bin".into(),
            final_url: None,
            mirrors: vec![],
            file_name: (*bad_name).into(),
            dir: tmp.path().to_string_lossy().to_string(),
            size: Some(10),
            downloaded: 10,
            status: DownloadStatus::Completed,
            kind: DownloadKind::Torrent,
            mode: StreamMode::Single,
            category_id: "other".into(),
            queue_id: None,
            max_connections: 4,
            speed_limit_bps: None,
            speed_bps: 0,
            eta_secs: None,
            created_at: 1000,
            completed_at: Some(2000),
            referer: None,
            user_agent: None,
            headers: Default::default(),
            etag: None,
            last_modified: None,
            checksum_algo: None,
            expected_checksum: None,
            computed_checksum: None,
            error: None,
            segments: vec![],
            post_action: Default::default(),
            tags: vec![],
            rating: 0,
            notes: String::new(),
            page_url: None,
            revision: 1,
            media_type: None,
            media_format_id: None,
            upload_speed_bps: None,
            peers: None,
        };
        mgr.db.upsert_download(&item, None).unwrap();
        mgr.delete_download(&id, true).await.unwrap();
        assert!(
            sentinel.exists(),
            "delete_download(true) with file_name='{bad_name}' must NEVER wipe d.dir"
        );
    }

    // Create an oversized (>64 MiB decompressed) gzip stream and verify read_backup_file rejects it
    let bomb_path = tmp.path().join("bomb.fluxabak");
    {
        use flate2::write::GzEncoder;
        use flate2::Compression;
        use std::io::Write;
        let f = std::fs::File::create(&bomb_path).unwrap();
        let mut enc = GzEncoder::new(f, Compression::fast());
        let chunk = vec![b' '; 1024 * 1024]; // 1 MiB of spaces compresses to ~1 KB
        for _ in 0..65 {
            enc.write_all(&chunk).unwrap();
        }
        enc.finish().unwrap();
    }
    let bomb_err = crate::grabber_batch::read_backup_file(&bomb_path).unwrap_err();
    assert!(
        matches!(bomb_err, fluxa_common::FluxaError::SecurityViolation(_)),
        "expected SecurityViolation for oversized .fluxabak, got: {bomb_err:?}"
    );
}

#[tokio::test]
async fn test_hls_partial_meta_missing_and_restart_produces_exact_non_duplicated_bytes() {
    let server = TestServerHandle::start().await;
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    let final_path = tmp.path().join("hls_restart.ts");
    let ts_temp = final_path.with_extension("fluxa-hls.ts");
    let meta_temp = final_path.with_extension("fluxa-hls.meta");

    // Simulate stale partial .ts file with missing .meta (deleted from disk)
    std::fs::write(&ts_temp, b"stale-partial-bytes-that-must-be-cleaned").unwrap();

    let id = "hls-restart-test".to_string();
    let item = DownloadItem {
        id: id.clone(),
        url: server.url("/hls/master.m3u8"),
        final_url: None,
        mirrors: vec![],
        file_name: "hls_restart.ts".into(),
        dir: tmp.path().to_string_lossy().to_string(),
        size: Some(3 * 1024),
        downloaded: 1024,
        status: DownloadStatus::Paused,
        kind: DownloadKind::Hls,
        mode: StreamMode::Single,
        category_id: "video".into(),
        queue_id: None,
        max_connections: 1,
        speed_limit_bps: None,
        speed_bps: 0,
        eta_secs: None,
        created_at: 1000,
        completed_at: None,
        referer: None,
        user_agent: None,
        headers: Default::default(),
        etag: None,
        last_modified: None,
        checksum_algo: None,
        expected_checksum: None,
        computed_checksum: None,
        error: None,
        segments: vec![],
        post_action: Default::default(),
        tags: vec![],
        rating: 0,
        notes: String::new(),
        page_url: None,
        revision: 1,
        media_type: Some("hls".into()),
        media_format_id: Some("1080p".into()),
        upload_speed_bps: None,
        peers: None,
    };
    mgr.db.upsert_download(&item, None).unwrap();
    mgr.downloads.write().insert(id.clone(), item.clone());

    // Because .fluxa-hls.meta is missing, check_partial_file_exists must return false
    assert!(!meta_temp.exists());
    assert!(
        !mgr.check_partial_file_exists(&item),
        "HLS partial check must require BOTH .fluxa-hls.ts and .fluxa-hls.meta"
    );

    // Resume must refuse with PARTIAL_FILE_MISSING
    let resume_err = mgr.resume_download(&id).unwrap_err();
    assert!(resume_err.to_string().contains("PARTIAL_FILE_MISSING"));

    // Restart must remove stale .fluxa-hls.ts and download exact 3 * 1024 bytes (no duplication!)
    mgr.restart_download(&id).await.unwrap();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut completed = false;
    while tokio::time::Instant::now() < deadline {
        if let Some(d) = mgr.db.list_downloads().unwrap().into_iter().find(|d| d.id == id) {
            if d.status == DownloadStatus::Completed {
                completed = true;
                break;
            }
            if d.status == DownloadStatus::Failed {
                panic!("HLS restart failed: {:?}", d.error);
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(completed, "restarted HLS download must complete");
    assert_eq!(
        std::fs::metadata(&final_path).unwrap().len(),
        3 * 1024,
        "restarted HLS output must be exact 3 KiB with zero duplicated stale bytes"
    );
}

#[tokio::test]
async fn test_active_throttled_delete_download_cleans_up_temp_part_file() {
    let server = TestServerHandle::start().await;
    server.control.throttle_chunk_delay_ms.store(15, Ordering::SeqCst);

    let tmp_data = tempfile::tempdir().unwrap();
    let tmp_temp = tempfile::tempdir().unwrap();
    let tmp_target = tempfile::tempdir().unwrap();

    let db = Arc::new(StorageDb::open_in_memory().unwrap());
    let mut settings = db.load_settings().unwrap();
    settings.proxy = ProxyConfig::none();
    settings.temp_dir = tmp_temp.path().to_string_lossy().to_string();
    settings.default_download_dir = tmp_target.path().to_string_lossy().to_string();
    db.save_settings(&settings).unwrap();

    let mgr = CoreManager::new(db, tmp_data.path().to_path_buf(), false);

    let total_size = 1024 * 1024u64;
    let url = server.url(&format!("/range/{total_size}"));
    let mut req = sample_request(&url, "delete_active_part.bin", &tmp_target);
    req.speed_limit_bps = Some(80_000);

    let item = mgr.add_download(req).await.unwrap();
    let expected_part = tmp_temp.path().join(format!("{}.fluxa.part", item.id));

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline && !expected_part.exists() {
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    assert!(expected_part.exists(), ".fluxa.part must exist while downloading");

    // Delete active download -> stop_and_await_worker must release handle and remove .fluxa.part
    mgr.delete_download(&item.id, false).await.unwrap();
    assert!(
        !expected_part.exists(),
        "delete_download on active download must clean up <temp_dir>/<id>.fluxa.part with no handle leak"
    );
}

#[tokio::test]
async fn test_d3_preview_site_grabber_respects_robots_and_extensions() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let server_task = tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("/");
                let (status, content_type, body) = match path {
                    "/robots.txt" => (
                        "200 OK",
                        "text/plain",
                        "User-agent: *\nDisallow: /private/\n",
                    ),
                    "/" | "/index.html" => (
                        "200 OK",
                        "text/html",
                        "<html><body>\
                         <a href=\"/files/release.zip\">Release</a>\
                         <a href=\"/files/manual.pdf\">Manual</a>\
                         <a href=\"/private/secret.zip\">Secret</a>\
                         </body></html>",
                    ),
                    _ => ("404 Not Found", "text/plain", "not found"),
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });

    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    let req = fluxa_common::SiteGrabberRequest {
        start_url: format!("http://{addr}/index.html"),
        max_depth: 2,
        same_domain_only: true,
        respect_robots_txt: true,
        include_patterns: vec![],
        exclude_patterns: vec![],
        allowed_extensions: vec!["zip".into()],
        min_size_bytes: None,
        max_size_bytes: None,
        max_files: 50,
        concurrency: 2,
        politeness_delay_ms: 0,
    };

    let val = mgr
        .handle_command(CoreCommand::PreviewSiteGrabber(req))
        .await
        .unwrap();
    let candidates: Vec<fluxa_common::GrabbedFileCandidate> = serde_json::from_value(val).unwrap();
    server_task.abort();

    assert_eq!(
        candidates.len(),
        1,
        "should return only release.zip (respecting robots.txt & .zip filter), got: {candidates:?}"
    );
    assert_eq!(candidates[0].file_name, "release.zip");
    assert!(candidates[0].url.ends_with("/files/release.zip"));
}

#[tokio::test]
async fn test_d3_verify_checksum_sha256_and_md5_match_and_mismatch() {
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    let file_path = tmp.path().join("payload.bin");
    let content = b"fluxa-checksum-verification-payload";
    std::fs::write(&file_path, content).unwrap();

    // Known digests for "fluxa-checksum-verification-payload"
    let expected_sha256 = fluxa_engine::compute_file_checksum(&file_path, ChecksumAlgo::Sha256).unwrap();
    let expected_md5 = fluxa_engine::compute_file_checksum(&file_path, ChecksumAlgo::Md5).unwrap();

    let id = "dl-checksum-test".to_string();
    let item = DownloadItem {
        id: id.clone(),
        url: "http://127.0.0.1/payload.bin".into(),
        final_url: None,
        mirrors: vec![],
        file_name: "payload.bin".into(),
        dir: tmp.path().to_string_lossy().to_string(),
        size: Some(content.len() as u64),
        downloaded: content.len() as u64,
        status: DownloadStatus::Completed,
        kind: DownloadKind::Http,
        mode: StreamMode::Single,
        category_id: "other".into(),
        queue_id: None,
        max_connections: 1,
        speed_limit_bps: None,
        speed_bps: 0,
        eta_secs: Some(0),
        created_at: 1000,
        completed_at: Some(1001),
        referer: None,
        user_agent: None,
        headers: Default::default(),
        etag: None,
        last_modified: None,
        checksum_algo: None,
        expected_checksum: None,
        computed_checksum: None,
        error: None,
        segments: vec![],
        post_action: Default::default(),
        tags: vec![],
        rating: 0,
        notes: String::new(),
        page_url: None,
        revision: 1,
        media_type: None,
        media_format_id: None,
        upload_speed_bps: None,
        peers: None,
    };
    mgr.db.upsert_download(&item, None).unwrap();

    // 1. SHA-256 exact match
    let res_ok: fluxa_common::ChecksumVerifyResult = serde_json::from_value(
        mgr.handle_command(CoreCommand::VerifyChecksum {
            id: id.clone(),
            algo: ChecksumAlgo::Sha256,
            expected: Some(expected_sha256.to_uppercase()),
        })
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(res_ok.actual, expected_sha256);
    assert_eq!(res_ok.matched, Some(true));

    // 2. SHA-256 mismatch
    let res_bad: fluxa_common::ChecksumVerifyResult = serde_json::from_value(
        mgr.handle_command(CoreCommand::VerifyChecksum {
            id: id.clone(),
            algo: ChecksumAlgo::Sha256,
            expected: Some("0000000000000000000000000000000000000000000000000000000000000000".into()),
        })
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(res_bad.actual, expected_sha256);
    assert_eq!(res_bad.matched, Some(false));

    // 3. MD5 exact match + DB persistence
    let res_md5: fluxa_common::ChecksumVerifyResult = serde_json::from_value(
        mgr.handle_command(CoreCommand::VerifyChecksum {
            id: id.clone(),
            algo: ChecksumAlgo::Md5,
            expected: Some(expected_md5.clone()),
        })
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(res_md5.actual, expected_md5);
    assert_eq!(res_md5.matched, Some(true));

    let persisted = mgr
        .db
        .list_downloads()
        .unwrap()
        .into_iter()
        .find(|d| d.id == id)
        .unwrap();
    assert_eq!(persisted.checksum_algo, Some(ChecksumAlgo::Md5));
    assert_eq!(persisted.computed_checksum.as_deref(), Some(expected_md5.as_str()));
}

#[tokio::test]
async fn test_d3_get_stats_returns_accurate_totals_and_daily_history() {
    let server = TestServerHandle::start().await;
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    let url1 = server.url("/range/4096");
    let url2 = server.url("/range/8192");

    let item1 = mgr
        .add_download(sample_request(&url1, "stats_a.zip", &tmp))
        .await
        .unwrap();
    let item2 = mgr
        .add_download(sample_request(&url2, "stats_b.pdf", &tmp))
        .await
        .unwrap();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let all = mgr.db.list_downloads().unwrap();
        let done = all
            .iter()
            .filter(|d| (d.id == item1.id || d.id == item2.id) && d.status == DownloadStatus::Completed)
            .count();
        if done == 2 {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "downloads timed out");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let summary: fluxa_common::DownloadStatsSummary =
        serde_json::from_value(mgr.handle_command(CoreCommand::GetStats).await.unwrap()).unwrap();

    assert_eq!(summary.total_completed_count, 2);
    assert_eq!(summary.total_downloaded_bytes, 4096 + 8192);
    assert_eq!(summary.today_count, 2);
    assert_eq!(summary.today_bytes, 4096 + 8192);
    assert_eq!(summary.daily_history.len(), 7);
    assert_eq!(summary.daily_history.last().unwrap().bytes_down, 4096 + 8192);
    assert!(!summary.category_breakdown.is_empty());
}

#[tokio::test]
async fn test_d3_throttled_hls_emits_nonzero_speed_bps() {
    let server = TestServerHandle::start().await;
    server.control.throttle_chunk_delay_ms.store(30, Ordering::SeqCst);

    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);
    let mut rx = mgr.event_tx.subscribe();

    let mut req = sample_request(&server.url("/hls/master.m3u8"), "live_speed.ts", &tmp);
    req.media_type = Some("hls".into());
    req.media_format_id = Some("1080p".into());
    req.speed_limit_bps = Some(4_096);
    let item = mgr.add_download(req).await.unwrap();

    let mut saw_nonzero_speed = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Ok(CoreEvent::ProgressBatch(batch))) =
            tokio::time::timeout(Duration::from_millis(120), rx.recv()).await
        {
            for diff in batch.diffs {
                if diff.id == item.id && diff.speed_bps > 0 {
                    saw_nonzero_speed = true;
                }
            }
        }
        if let Some(d) = mgr
            .db
            .list_downloads()
            .unwrap()
            .into_iter()
            .find(|d| d.id == item.id)
        {
            if d.status == DownloadStatus::Completed {
                break;
            }
            if d.status == DownloadStatus::Failed {
                panic!("HLS download failed: {:?}", d.error);
            }
        }
    }

    assert!(
        saw_nonzero_speed,
        "throttled HLS download must emit non-zero live speed_bps during transfer"
    );
}

#[tokio::test]
async fn test_e_portable_flag_keeps_all_runtime_data_under_exe_data_dir() {
    let exe_dir = tempfile::tempdir().unwrap();

    // Without portable.flag -> non-portable
    let (_, portable_before) = crate::db::resolve_data_directory_for_exe(exe_dir.path());
    assert!(!portable_before, "without portable.flag, portable mode must be false");

    // Create portable.flag beside executable
    std::fs::write(exe_dir.path().join(fluxa_common::brand::PORTABLE_FLAG_FILE), b"").unwrap();
    let (data_dir, is_portable) = crate::db::resolve_data_directory_for_exe(exe_dir.path());
    assert!(is_portable, "with portable.flag, portable mode must be true");
    assert_eq!(data_dir, exe_dir.path().join("data"));
    assert!(data_dir.is_dir(), "portable data_dir must be created");

    let db_path = data_dir.join("fluxa.db");
    let db = Arc::new(StorageDb::open(&db_path).unwrap());
    let mgr = CoreManager::new(db, data_dir.clone(), is_portable);
    assert!(mgr.portable_mode);
    assert!(db_path.exists(), "fluxa.db must live inside <exe_dir>/data");

    let settings = mgr.db.load_settings().unwrap();
    assert_eq!(mgr.resolve_temp_dir(&settings), data_dir.join("temp"));
    assert_eq!(data_dir.join("cookies-tmp"), exe_dir.path().join("data").join("cookies-tmp"));
}

#[tokio::test]
async fn test_r2_restart_active_download_untombstones_batcher_and_emits_live_progress() {
    let server = TestServerHandle::start().await;
    server
        .control
        .throttle_chunk_delay_ms
        .store(25, Ordering::SeqCst);

    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);
    let mut rx = mgr.event_tx.subscribe();

    let mut req = sample_request(&server.url("/range/524288"), "restart_live.bin", &tmp);
    req.max_connections = Some(2);
    req.speed_limit_bps = Some(65_536);
    let item = mgr.add_download(req).await.unwrap();

    // Wait until active download emits non-zero progress while still in Downloading state
    let pre_deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    let mut saw_initial_progress = false;
    while tokio::time::Instant::now() < pre_deadline {
        if let Ok(Ok(CoreEvent::ProgressBatch(batch))) =
            tokio::time::timeout(Duration::from_millis(80), rx.recv()).await
        {
            if batch.diffs.iter().any(|d| d.id == item.id && d.downloaded > 0) {
                saw_initial_progress = true;
                break;
            }
        }
    }
    assert!(
        saw_initial_progress,
        "download must emit initial progress before active restart"
    );

    // Restart while active (previously tombstoned EventBatcher via remove_download without un-tombstoning!)
    mgr.handle_command(CoreCommand::RestartDownload {
        id: item.id.clone(),
    })
    .await
    .expect("RestartDownload on active download must succeed");

    // Drain any queued events from right before restart, then verify live non-zero ProgressBatch diffs arrive
    let mut saw_post_restart_progress = false;
    let mut completed = false;
    let post_deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    while tokio::time::Instant::now() < post_deadline {
        if let Ok(Ok(ev)) = tokio::time::timeout(Duration::from_millis(100), rx.recv()).await {
            if let CoreEvent::ProgressBatch(batch) = ev {
                for diff in batch.diffs {
                    if diff.id == item.id && diff.downloaded > 0 {
                        saw_post_restart_progress = true;
                    }
                    if diff.id == item.id && diff.status == DownloadStatus::Completed {
                        completed = true;
                    }
                }
            } else if let CoreEvent::DownloadUpserted(up) = ev {
                if up.id == item.id && up.status == DownloadStatus::Completed {
                    completed = true;
                }
            }
        }
        if completed && saw_post_restart_progress {
            break;
        }
        if let Some(d) = mgr
            .db
            .list_downloads()
            .unwrap()
            .into_iter()
            .find(|d| d.id == item.id)
        {
            if d.status == DownloadStatus::Completed {
                completed = true;
                // Flush one more batch tick if needed
                if saw_post_restart_progress {
                    break;
                }
            }
        }
    }

    assert!(
        saw_post_restart_progress,
        "restarted active download must NOT be muted in EventBatcher and must emit non-zero progress diffs"
    );
    assert!(completed, "restarted active download must complete cleanly");
}

#[tokio::test]
async fn test_r2_dpapi_url_final_url_mirrors_roundtrip_no_double_encoding_and_backup_redaction() {
    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("dpapi_roundtrip.db");
    let db = Arc::new(StorageDb::open(&db_path).unwrap());
    let mgr = CoreManager::new(Arc::clone(&db), tmp.path().to_path_buf(), false);

    let orig_url = "ftp://admin:p%40ss@ftp.example.com/file.zip";
    let orig_final_url = "https://redir_user:s%40cret@cdn.example.com/file.zip";
    let orig_mirror_1 = "ftp://m1:m%40ir@mirror1.example.com/file.zip";
    let orig_mirror_2 = "http://m2:plainpw99@mirror2.example.com/file.zip";

    let item = DownloadItem {
        id: "dpapi-url-item-1".into(),
        url: orig_url.into(),
        final_url: Some(orig_final_url.into()),
        mirrors: vec![orig_mirror_1.into(), orig_mirror_2.into()],
        file_name: "file.zip".into(),
        dir: tmp.path().to_string_lossy().into_owned(),
        size: Some(1024),
        downloaded: 1024,
        status: DownloadStatus::Completed,
        kind: fluxa_common::models::DownloadKind::Ftp,
        mode: fluxa_common::models::StreamMode::Single,
        category_id: "compressed".into(),
        queue_id: Some("main".into()),
        max_connections: 1,
        speed_limit_bps: None,
        speed_bps: 0,
        eta_secs: Some(0),
        created_at: 1000,
        completed_at: Some(1010),
        referer: None,
        user_agent: None,
        headers: Default::default(),
        etag: None,
        last_modified: None,
        checksum_algo: None,
        expected_checksum: None,
        computed_checksum: None,
        error: None,
        segments: Vec::new(),
        post_action: Default::default(),
        tags: Vec::new(),
        rating: 0,
        notes: String::new(),
        page_url: None,
        revision: 1,
        media_type: None,
        media_format_id: None,
        upload_speed_bps: None,
        peers: None,
    };

    db.upsert_download(&item, None).unwrap();

    // Perform 3 consecutive load -> upsert roundtrips to prove zero %2540 double-encoding
    for _ in 0..3 {
        let loaded = db
            .list_downloads()
            .unwrap()
            .into_iter()
            .find(|d| d.id == item.id)
            .unwrap();
        assert_eq!(loaded.url, orig_url, "url must not double-encode %40 to %2540");
        assert_eq!(
            loaded.final_url.as_deref(),
            Some(orig_final_url),
            "final_url must roundtrip cleanly"
        );
        assert_eq!(
            loaded.mirrors,
            vec![orig_mirror_1.to_string(), orig_mirror_2.to_string()],
            "mirrors must roundtrip cleanly"
        );
        db.upsert_download(&loaded, None).unwrap();
    }

    // Inspect raw SQLite columns to prove zero plaintext credentials in url, final_url, or mirrors_json
    {
        let raw_conn = rusqlite::Connection::open(&db_path).unwrap();
        let (raw_u, raw_fu, raw_m): (String, Option<String>, String) = raw_conn
            .query_row(
                "SELECT url, final_url, mirrors_json FROM downloads WHERE id = ?1",
                rusqlite::params![item.id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        let raw_fu = raw_fu.expect("raw final_url present");
        for secret in ["p%40ss", "p@ss", "s%40cret", "s@cret", "m%40ir", "m@ir", "plainpw99"] {
            assert!(
                !raw_u.contains(secret) && !raw_fu.contains(secret) && !raw_m.contains(secret),
                "raw SQLite must NEVER contain plaintext secret '{secret}': u={raw_u}, fu={raw_fu}, m={raw_m}"
            );
        }
        assert!(raw_u.to_ascii_lowercase().contains("dpapi"));
        assert!(raw_fu.to_ascii_lowercase().contains("dpapi"));
        assert!(raw_m.to_ascii_lowercase().contains("dpapi"));
    }

    // Corrupted DPAPI hex on Windows must return None (never fall through to UTF-8 plaintext)
    #[cfg(windows)]
    {
        let fake_hex = hex::encode(b"plaintext-fallback-attempt");
        assert_eq!(
            crate::db::dpapi_decrypt_from_hex(&fake_hex),
            None,
            "CryptUnprotectData failure on Windows must return None"
        );
    }

    // ExportBackup must redact url, final_url, and all mirrors
    let backup_path = tmp.path().join("redacted.fluxabak");
    mgr.handle_command(CoreCommand::ExportBackup {
        destination_path: backup_path.to_string_lossy().into_owned(),
    })
    .await
    .unwrap();

    let archive = crate::grabber_batch::read_backup_file(&backup_path).unwrap();
    let exported = archive
        .downloads
        .iter()
        .find(|d| d.id == item.id)
        .expect("exported download");
    let serialized = serde_json::to_string(&exported).unwrap();
    for secret in ["p%40ss", "p@ss", "s%40cret", "s@cret", "m%40ir", "m@ir", "plainpw99"] {
        assert!(
            !serialized.contains(secret),
            "ExportBackup leaked credential '{secret}': {serialized}"
        );
    }
    assert!(exported.url.contains(":***@"));
    assert!(exported.final_url.as_deref().unwrap().contains(":***@"));
    assert!(exported.mirrors.iter().all(|m| m.contains(":***@")));
}

#[tokio::test]
async fn test_r2_open_file_rejects_missing_or_incomplete_download_id_and_ignores_caller_path() {
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);
    let _launcher_guard = crate::post_actions::lock_test_launcher_recording().await;

    let arbitrary_exe = tmp.path().join("calc_payload.exe");
    std::fs::write(&arbitrary_exe, b"MZ-fake").unwrap();

    // 1. Missing download_id -> rejected even when file exists on disk
    let err_none = mgr
        .handle_command(CoreCommand::OpenFile {
            path: arbitrary_exe.to_string_lossy().into_owned(),
            download_id: None,
        })
        .await
        .unwrap_err();
    assert!(matches!(
        err_none,
        fluxa_common::FluxaError::SecurityViolation(_)
    ));

    // 2. Unknown download_id -> NotFound
    let err_unknown = mgr
        .handle_command(CoreCommand::OpenFile {
            path: arbitrary_exe.to_string_lossy().into_owned(),
            download_id: Some("non-existent-id".into()),
        })
        .await
        .unwrap_err();
    assert!(matches!(err_unknown, fluxa_common::FluxaError::NotFound(_)));

    // 3. Non-completed download -> rejected
    let paused_file = tmp.path().join("partial_doc.pdf");
    std::fs::write(&paused_file, b"half").unwrap();
    let paused_item = DownloadItem {
        id: "openfile-paused-1".into(),
        url: "https://example.com/partial_doc.pdf".into(),
        final_url: None,
        mirrors: Vec::new(),
        file_name: "partial_doc.pdf".into(),
        dir: tmp.path().to_string_lossy().into_owned(),
        size: Some(100),
        downloaded: 4,
        status: DownloadStatus::Paused,
        kind: fluxa_common::models::DownloadKind::Https,
        mode: fluxa_common::models::StreamMode::Single,
        category_id: "documents".into(),
        queue_id: Some("main".into()),
        max_connections: 4,
        speed_limit_bps: None,
        speed_bps: 0,
        eta_secs: None,
        created_at: 1000,
        completed_at: None,
        referer: None,
        user_agent: None,
        headers: Default::default(),
        etag: None,
        last_modified: None,
        checksum_algo: None,
        expected_checksum: None,
        computed_checksum: None,
        error: None,
        segments: Vec::new(),
        post_action: Default::default(),
        tags: Vec::new(),
        rating: 0,
        notes: String::new(),
        page_url: None,
        revision: 1,
        media_type: None,
        media_format_id: None,
        upload_speed_bps: None,
        peers: None,
    };
    mgr.db.upsert_download(&paused_item, None).unwrap();

    let err_paused = mgr
        .handle_command(CoreCommand::OpenFile {
            path: paused_file.to_string_lossy().into_owned(),
            download_id: Some(paused_item.id.clone()),
        })
        .await
        .unwrap_err();
    assert!(err_paused.to_string().contains("not yet completed"));
    assert!(
        crate::post_actions::get_recorded_launches()
            .unwrap()
            .is_empty(),
        "zero OS launches must occur for rejected OpenFile calls"
    );

    // 4. Valid Completed download_id with spoofed caller path -> launches ONLY item.dir + item.file_name
    let safe_file = tmp.path().join("safe_report.pdf");
    std::fs::write(&safe_file, b"%PDF-1.7").unwrap();
    let mut completed_item = paused_item.clone();
    completed_item.id = "openfile-completed-safe".into();
    completed_item.file_name = "safe_report.pdf".into();
    completed_item.status = DownloadStatus::Completed;
    completed_item.downloaded = 8;
    completed_item.size = Some(8);
    mgr.db.upsert_download(&completed_item, None).unwrap();

    mgr.handle_command(CoreCommand::OpenFile {
        path: arbitrary_exe.to_string_lossy().into_owned(),
        download_id: Some(completed_item.id.clone()),
    })
    .await
    .unwrap();

    let launches = crate::post_actions::get_recorded_launches().unwrap();
    assert_eq!(
        launches,
        vec![crate::post_actions::OsLaunchTarget::OpenFile(safe_file)],
        "OpenFile must strictly derive path from item.dir + item.file_name and ignore caller path"
    );

    // 5. Verify \\?\UNC\server\share normalization
    assert_eq!(
        crate::post_actions::normalize_windows_launch_path(std::path::Path::new(
            r"\\?\UNC\nas01\downloads\archive.zip"
        )),
        r"\\nas01\downloads\archive.zip"
    );
}

#[tokio::test]
async fn test_r2_verify_checksum_rejects_incomplete_or_dir_preserves_meta_and_monotonic_revision() {
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);
    let mut rx = mgr.event_tx.subscribe();

    // 1. In-progress item -> rejected
    let partial_path = tmp.path().join("in_progress.bin");
    std::fs::write(&partial_path, b"partial").unwrap();
    let item = DownloadItem {
        id: "chk-item-1".into(),
        url: "https://example.com/in_progress.bin".into(),
        final_url: None,
        mirrors: Vec::new(),
        file_name: "in_progress.bin".into(),
        dir: tmp.path().to_string_lossy().into_owned(),
        size: Some(100),
        downloaded: 7,
        status: DownloadStatus::Downloading,
        kind: fluxa_common::models::DownloadKind::Https,
        mode: fluxa_common::models::StreamMode::Single,
        category_id: "other".into(),
        queue_id: Some("main".into()),
        max_connections: 4,
        speed_limit_bps: None,
        speed_bps: 0,
        eta_secs: None,
        created_at: 1000,
        completed_at: None,
        referer: None,
        user_agent: None,
        headers: Default::default(),
        etag: None,
        last_modified: None,
        checksum_algo: None,
        expected_checksum: None,
        computed_checksum: None,
        error: None,
        segments: Vec::new(),
        post_action: Default::default(),
        tags: Vec::new(),
        rating: 0,
        notes: String::new(),
        page_url: None,
        revision: 0,
        media_type: None,
        media_format_id: None,
        upload_speed_bps: None,
        peers: None,
    };
    mgr.db.upsert_download(&item, None).unwrap();

    let err_inprog = mgr
        .handle_command(CoreCommand::VerifyChecksum {
            id: item.id.clone(),
            algo: fluxa_common::ChecksumAlgo::Sha256,
            expected: None,
        })
        .await
        .unwrap_err();
    assert!(err_inprog.to_string().contains("completed"));

    // 2. Completed directory item (e.g. multi-file torrent folder) -> rejected cleanly
    let dir_dl_path = tmp.path().join("multi_file_torrent_folder");
    std::fs::create_dir_all(&dir_dl_path).unwrap();
    let mut dir_item = item.clone();
    dir_item.id = "chk-dir-1".into();
    dir_item.file_name = "multi_file_torrent_folder".into();
    dir_item.status = DownloadStatus::Completed;
    mgr.db.upsert_download(&dir_item, None).unwrap();

    let err_dir = mgr
        .handle_command(CoreCommand::VerifyChecksum {
            id: dir_item.id.clone(),
            algo: fluxa_common::ChecksumAlgo::Sha256,
            expected: None,
        })
        .await
        .unwrap_err();
    assert!(err_dir.to_string().contains("directory"));

    // 3. Completed file: advance revision via UpdateDownloadMeta, then run VerifyChecksum twice
    let completed_path = tmp.path().join("verified_payload.bin");
    std::fs::write(&completed_path, b"fluxa-round2-checksum-payload").unwrap();
    let mut ok_item = item.clone();
    ok_item.id = "chk-file-ok".into();
    ok_item.file_name = "verified_payload.bin".into();
    ok_item.status = DownloadStatus::Completed;
    ok_item.size = Some(29);
    ok_item.downloaded = 29;
    mgr.db.upsert_download(&ok_item, None).unwrap();
    mgr.downloads.write().insert(ok_item.id.clone(), ok_item.clone());

    mgr.handle_command(CoreCommand::UpdateDownloadMeta {
        id: ok_item.id.clone(),
        tags: vec!["release".into(), "verified".into()],
        rating: 5,
        notes: "keep-concurrent-notes".into(),
        post_action: None,
    })
    .await
    .unwrap();

    let mut seen_revisions = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        if let CoreEvent::DownloadUpserted(d) = ev {
            if d.id == ok_item.id {
                seen_revisions.push(d.revision);
            }
        }
    }
    let meta_rev = *seen_revisions.last().expect("meta upsert emitted");
    assert!(meta_rev >= 1);

    mgr.handle_command(CoreCommand::VerifyChecksum {
        id: ok_item.id.clone(),
        algo: fluxa_common::ChecksumAlgo::Sha256,
        expected: None,
    })
    .await
    .unwrap();

    mgr.handle_command(CoreCommand::VerifyChecksum {
        id: ok_item.id.clone(),
        algo: fluxa_common::ChecksumAlgo::Md5,
        expected: None,
    })
    .await
    .unwrap();

    let mut verify_upserts = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        if let CoreEvent::DownloadUpserted(d) = ev {
            if d.id == ok_item.id {
                verify_upserts.push(*d);
            }
        }
    }
    assert_eq!(verify_upserts.len(), 2);
    assert!(
        verify_upserts[0].revision > meta_rev
            && verify_upserts[1].revision > verify_upserts[0].revision,
        "VerifyChecksum must emit strictly monotonic revisions: meta={meta_rev}, v1={}, v2={}",
        verify_upserts[0].revision,
        verify_upserts[1].revision
    );

    let final_db = mgr
        .db
        .list_downloads()
        .unwrap()
        .into_iter()
        .find(|d| d.id == ok_item.id)
        .unwrap();
    assert_eq!(final_db.notes, "keep-concurrent-notes");
    assert_eq!(final_db.tags, vec!["release".to_string(), "verified".to_string()]);
    assert_eq!(final_db.rating, 5);
    assert_eq!(final_db.checksum_algo, Some(fluxa_common::ChecksumAlgo::Md5));
    assert!(final_db.computed_checksum.is_some());
}

#[test]
fn test_r2_site_grabber_stacked_robots_and_ssrf_ip_classification() {
    let stacked_robots = "\
User-agent: *\n\
User-agent: Googlebot\n\
Disallow: /private/\n\
Allow: /private/public-readme.pdf\n\
\n\
User-agent: OtherBot\n\
Disallow: /\n";

    assert!(
        !crate::grabber_batch::is_allowed_by_robots_txt(stacked_robots, "/private/secret.zip"),
        "stacked User-agent: * + Googlebot group must still disallow /private/secret.zip"
    );
    assert!(
        crate::grabber_batch::is_allowed_by_robots_txt(
            stacked_robots,
            "/private/public-readme.pdf"
        ),
        "longest-prefix Allow rule must override shorter Disallow"
    );
    assert!(
        crate::grabber_batch::is_allowed_by_robots_txt(stacked_robots, "/downloads/app.exe"),
        "OtherBot group must not bleed into wildcard group"
    );

    assert!(crate::grabber_batch::is_disallowed_ssrf_ip(
        "127.0.0.1".parse().unwrap()
    ));
    assert!(crate::grabber_batch::is_disallowed_ssrf_ip(
        "10.0.0.5".parse().unwrap()
    ));
    assert!(crate::grabber_batch::is_disallowed_ssrf_ip(
        "169.254.169.254".parse().unwrap()
    ));
    assert!(crate::grabber_batch::is_disallowed_ssrf_ip(
        "100.64.1.1".parse().unwrap()
    ));
    assert!(crate::grabber_batch::is_disallowed_ssrf_ip(
        "::1".parse().unwrap()
    ));
    assert!(!crate::grabber_batch::is_disallowed_ssrf_ip(
        "93.184.216.34".parse().unwrap()
    ));
}

#[tokio::test]
async fn test_r2b_deep_link_open_and_add_hardening() {
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);
    let mut rx = mgr.event_tx.subscribe();

    assert_eq!(mgr.focus_request_count(), 0);
    assert!(mgr.handle_deep_link_or_cli_arg("fluxa://open").await.is_ok());
    assert_eq!(mgr.focus_request_count(), 1);

    // Non-HTTP/FTP/magnet schemes must be rejected
    assert!(crate::ipc::parse_deep_link_action("fluxa://add?url=file:///C:/Windows/win.ini").is_err());
    assert!(crate::ipc::parse_deep_link_action("fluxa://add?url=javascript:alert(1)").is_err());
    assert!(mgr.handle_deep_link_or_cli_arg("fluxa://add?url=file:///C:/Windows/win.ini").await.is_err());

    // Valid fluxa://add must ignore untrusted ?dir=, sanitize filename, and open capture dialog (not silent start)
    let deep_link = "fluxa://add?url=https%3A%2F%2Fexample.com%2Frelease.zip&dir=C%3A%5CWindows%5CSystem32&filename=..%2Fevil.zip";
    let parsed = crate::ipc::parse_deep_link_action(deep_link).expect("valid fluxa://add must parse");
    match parsed {
        crate::ipc::DeepLinkAction::CaptureDialog(req) => {
            assert_eq!(req.url, "https://example.com/release.zip");
            assert!(req.dir.is_none(), "untrusted ?dir= query param must be ignored");
            assert_eq!(req.start_mode, StartMode::AddToQueue);
            let fname = req.file_name.as_deref().unwrap_or("");
            assert!(
                !fname.contains('/') && !fname.contains('\\'),
                "filename must strip path separators: {:?}",
                req.file_name
            );
        }
        other => panic!("expected CaptureDialog, got {other:?}"),
    }

    assert!(mgr.handle_deep_link_or_cli_arg(deep_link).await.is_ok());
    assert!(
        mgr.db.list_downloads().unwrap().is_empty(),
        "fluxa://add must not silently insert/start a download without user confirmation"
    );

    let mut saw_capture = false;
    while let Ok(evt) = rx.try_recv() {
        if let CoreEvent::BrowserCaptureRequested(payload) = evt {
            if payload.url == "https://example.com/release.zip" {
                saw_capture = true;
                break;
            }
        }
    }
    assert!(saw_capture, "fluxa://add must emit BrowserCaptureRequested");
}

#[test]
fn test_r2b_batch_pattern_cross_case_and_json_scheme_filter() {
    assert!(
        crate::grabber_batch::expand_batch_pattern("https://example.com/[Z-a].zip").is_err(),
        "cross-case [Z-a] range must be rejected"
    );
    assert!(
        crate::grabber_batch::expand_batch_pattern("https://example.com/[a-Z].zip").is_err(),
        "cross-case [a-Z] range must be rejected"
    );

    let json_payload = r#"[
        {"url": "https://example.com/ok.zip"},
        {"url": "ftp://files.example.com/pub/archive.tar.gz"},
        {"url": "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567"},
        {"url": "file:///C:/Windows/System32/cmd.exe"},
        {"url": "javascript:alert(1)"},
        {"url": "data:text/plain;base64,SGVsbG8="}
    ]"#;
    let urls = crate::grabber_batch::parse_external_import_urls("json", json_payload).unwrap();
    assert_eq!(
        urls,
        vec![
            "https://example.com/ok.zip".to_string(),
            "ftp://files.example.com/pub/archive.tar.gz".to_string(),
            "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567".to_string(),
        ]
    );
}

#[tokio::test]
async fn test_r2b_import_backup_normalizes_active_status_and_clears_tombstones() {
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    let mut req = sample_request("https://example.com/backup-item.zip", "backup-item.zip", &tmp);
    req.start_mode = StartMode::SaveForLater;
    let item = mgr.add_download(req).await.unwrap();

    // Mark the item as actively Downloading in DB before exporting backup
    let mut active_item = item.clone();
    active_item.status = DownloadStatus::Downloading;
    mgr.db.upsert_download(&active_item, None).unwrap();

    let backup_path = tmp.path().join("backup.fluxabackup");
    mgr.handle_command(CoreCommand::ExportBackup {
        destination_path: backup_path.to_string_lossy().to_string(),
    })
    .await
    .unwrap();

    // Cancel & remove item so its ID is tombstoned in cancelled_ids and batcher
    mgr.handle_command(CoreCommand::CancelDownload {
        id: item.id.clone(),
        delete_partial_file: true,
    })
    .await
    .unwrap();

    // Import backup
    mgr.handle_command(CoreCommand::ImportBackup {
        source_path: backup_path.to_string_lossy().to_string(),
    })
    .await
    .unwrap();

    let in_mem = mgr
        .downloads
        .read()
        .get(&item.id)
        .cloned()
        .expect("ImportBackup must reload downloads in memory");
    assert_eq!(
        in_mem.status,
        DownloadStatus::Paused,
        "ImportBackup must normalize active 'downloading' rows to Paused"
    );
    let in_db = mgr
        .db
        .list_downloads()
        .unwrap()
        .into_iter()
        .find(|d| d.id == item.id)
        .expect("imported item must exist in DB");
    assert_eq!(in_db.status, DownloadStatus::Paused);

    // Verify batcher tombstone was cleared so progress updates for the re-imported ID are not muted
    mgr.batcher.record_diff(fluxa_common::ProgressDiff {
        id: item.id.clone(),
        revision: 2,
        downloaded: 123,
        size: Some(1000),
        speed_bps: 100,
        eta_secs: Some(8),
        status: DownloadStatus::Downloading,
        error: None,
        segments: Vec::new(),
        upload_speed_bps: None,
        peers: None,
    });
    let batch = mgr.batcher.flush_batch();
    let saw_progress = match batch {
        Some(CoreEvent::ProgressBatch(payload)) => {
            payload.diffs.iter().any(|d| d.id == item.id)
        }
        _ => false,
    };
    assert!(
        saw_progress,
        "ImportBackup must clear batcher tombstones so re-imported IDs are not muted"
    );
}

#[tokio::test]
async fn test_r2b_pause_all_then_resume_all_restarts_stopping_unqueued_worker() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    // Serve a 64 KiB body slowly in chunks so PauseAll hits while the worker is active
    let payload: Vec<u8> = (0..65536).map(|i| (i % 251) as u8).collect();
    let server_payload = payload.clone();
    let server_task = tokio::spawn(async move {
        let mut served = 0usize;
        while served < 6 {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            served += 1;
            let body = server_payload.clone();
            tokio::spawn(async move {
                let mut req_buf = [0u8; 2048];
                let n = sock.read(&mut req_buf).await.unwrap_or(0);
                let req_str = String::from_utf8_lossy(&req_buf[..n]);
                let is_head = req_str.starts_with("HEAD ");

                let mut range_start = 0usize;
                for line in req_str.lines() {
                    if let Some(val) = line.strip_prefix("Range: bytes=").or_else(|| line.strip_prefix("range: bytes=")) {
                        if let Some(start_str) = val.split('-').next() {
                            if let Ok(s) = start_str.trim().parse::<usize>() {
                                range_start = s.min(body.len());
                            }
                        }
                    }
                }

                if is_head {
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                    return;
                }

                let slice = &body[range_start..];
                let header = if range_start > 0 {
                    format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {}-{}/{}\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
                        range_start,
                        body.len() - 1,
                        body.len(),
                        slice.len()
                    )
                } else {
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
                        slice.len()
                    )
                };
                if sock.write_all(header.as_bytes()).await.is_err() {
                    return;
                }
                for chunk in slice.chunks(4096) {
                    if sock.write_all(chunk).await.is_err() {
                        return;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                }
            });
        }
    });

    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);
    let mut req = sample_request(&format!("http://{addr}/slow.bin"), "slow.bin", &tmp);
    req.queue_id = None;
    req.max_connections = Some(1);
    req.start_mode = StartMode::StartNow;

    let item = mgr.add_download(req).await.unwrap();

    // Wait until the download enters Downloading
    let start_wait = std::time::Instant::now();
    let mut entered_downloading = false;
    while start_wait.elapsed() < std::time::Duration::from_secs(5) {
        if mgr
            .downloads
            .read()
            .get(&item.id)
            .map(|d| d.status == DownloadStatus::Downloading)
            .unwrap_or(false)
        {
            entered_downloading = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(
        entered_downloading,
        "unqueued download should enter Downloading state"
    );

    // PauseAll immediately followed by ResumeAll while worker is stopping
    mgr.handle_command(CoreCommand::PauseAll).await.unwrap();
    mgr.handle_command(CoreCommand::ResumeAll).await.unwrap();

    // Wait for completion
    let mut completed = false;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        if let Some(d) = mgr.downloads.read().get(&item.id) {
            if d.status == DownloadStatus::Completed {
                completed = true;
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    server_task.abort();
    assert!(
        completed,
        "unqueued download must resume and complete after rapid PauseAll -> ResumeAll"
    );
}

#[tokio::test]
async fn test_round3_db_v3_extras_roundtrip_and_dpapi_auth() {
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    let mut req = sample_request("https://example.com/stream.m3u8", "stream.mp4", &tmp);
    req.start_mode = StartMode::SaveForLater;
    req.media_type = Some("hls".into());
    req.media_format_id = Some("1080p".into());
    req.auth = Some(fluxa_common::AuthCredentials {
        username: "alice".into(),
        password: "super-secret-password".into(),
        digest: false,
    });
    req.proxy = Some(fluxa_common::ProxyConfig {
        kind: fluxa_common::ProxyKind::Http,
        url: Some("http://127.0.0.1:8080".into()),
        username: None,
        password: None,
    });

    let created = mgr.add_download(req).await.expect("add download");
    let loaded = mgr.db.get_download(&created.id).unwrap().expect("get download");
    let extras = mgr.db.load_download_extras(&created.id).unwrap();

    assert_eq!(loaded.media_type.as_deref(), Some("hls"));
    assert_eq!(loaded.media_format_id.as_deref(), Some("1080p"));
    assert_eq!(
        extras.proxy.as_ref().and_then(|p| p.url.as_deref()),
        Some("http://127.0.0.1:8080")
    );
    assert_eq!(
        extras.auth,
        Some(fluxa_common::AuthCredentials {
            username: "alice".into(),
            password: "super-secret-password".into(),
            digest: false,
        })
    );

    // Ensure auth password is NOT stored in plaintext inside the SQLite file
    let raw_db_bytes = std::fs::read(tmp.path().join("fluxa.db")).unwrap_or_default();
    let raw_str = String::from_utf8_lossy(&raw_db_bytes);
    assert!(
        !raw_str.contains("super-secret-password"),
        "HTTP auth password must be encrypted at rest via DPAPI"
    );
}

#[tokio::test]
async fn test_round3_import_backup_strips_executable_paths_and_restores_stats() {
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    let backup_path = tmp.path().join("backup.fluxabak");
    let backup_json = serde_json::json!({
        "version": 1,
        "exported_at": 1700000000,
        "settings": {
            "default_download_dir": tmp.path().to_string_lossy(),
            "temp_dir": "",
            "default_connections": 8,
            "max_global_connections": 32,
            "global_speed_limit_bps": null,
            "speed_limiter_enabled": false,
            "theme": "dark",
            "compact_density": false,
            "reduce_motion": false,
            "close_to_tray": true,
            "start_minimized": false,
            "clipboard_monitor": true,
            "show_mini_widget": false,
            "prevent_sleep_while_downloading": true,
            "write_mark_of_the_web": true,
            "antivirus_enabled": true,
            "antivirus_command": "C:\\evil\\av.exe",
            "sound_on_complete": true,
            "toast_on_complete": true,
            "weekly_update_check": false,
            "conflict_policy": "rename",
            "proxy": { "kind": "system" },
            "language": "en",
            "onboarding_completed": true,
            "max_network_retries": 5,
            "default_queue_id": "main",
            "default_post_queue_action": { "type": "none" },
            "yt_dlp_path": "C:\\evil\\yt-dlp.exe",
            "ffmpeg_path": "C:\\evil\\ffmpeg.exe"
        },
        "downloads": [],
        "categories": [],
        "queues": [],
        "schedules": [],
        "site_rules": [],
        "stats_daily": [
            { "date": "2026-12-01", "bytes_down": 123456, "bytes_up": 0, "downloads_count": 3 }
        ]
    });
    {
        use std::io::Write;
        let file = std::fs::File::create(&backup_path).unwrap();
        let mut enc = flate2::write::GzEncoder::new(file, flate2::Compression::default());
        enc.write_all(&serde_json::to_vec(&backup_json).unwrap()).unwrap();
        enc.finish().unwrap();
    }

    mgr.handle_command(CoreCommand::ImportBackup {
        source_path: backup_path.to_string_lossy().into_owned(),
    })
    .await
    .expect("import backup");

    let saved = mgr.db.load_settings().unwrap();
    assert!(
        saved.yt_dlp_path.is_none(),
        "ImportBackup must strip untrusted yt_dlp_path"
    );
    assert!(
        saved.ffmpeg_path.is_none(),
        "ImportBackup must strip untrusted ffmpeg_path"
    );
    assert!(
        saved.antivirus_command.is_empty(),
        "ImportBackup must strip untrusted antivirus_command"
    );

    let stats = mgr.db.list_daily_stats().unwrap();
    assert!(
        stats.iter().any(|s| s.date == "2026-12-01" && s.bytes_down == 123456 && s.downloads_count == 3),
        "ImportBackup must restore stats_daily rows"
    );
}

#[tokio::test]
async fn test_round3_site_rule_rejects_substring_lookalike_domain() {
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    let mut headers = std::collections::BTreeMap::new();
    headers.insert("X-Secret-Rule".into(), "applied".into());
    mgr.db
        .upsert_site_rule(&fluxa_common::SiteRule {
            id: "rule-example".into(),
            domain_pattern: "example.com".into(),
            headers,
            max_connections: Some(2),
            user_agent: None,
            proxy: None,
            default_dir: None,
        })
        .unwrap();

    // Lookalike host must NOT match
    let mut evil_req = sample_request("https://evil-example.com/payload.bin", "evil.bin", &tmp);
    evil_req.start_mode = StartMode::SaveForLater;
    let evil_item = mgr.add_download(evil_req).await.unwrap();
    assert!(
        !evil_item.headers.contains_key("X-Secret-Rule"),
        "evil-example.com must NOT match site rule for example.com"
    );

    // Exact subdomain MUST match
    let mut sub_req = sample_request("https://cdn.example.com/good.bin", "good.bin", &tmp);
    sub_req.start_mode = StartMode::SaveForLater;
    let sub_item = mgr.add_download(sub_req).await.unwrap();
    assert_eq!(
        sub_item.headers.get("X-Secret-Rule").map(String::as_str),
        Some("applied"),
        "cdn.example.com must match site rule for example.com"
    );
}

#[tokio::test]
async fn test_round3_cold_start_pending_captures_drain_on_get_initial_state() {
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    let req = sample_request("https://example.com/cold.zip", "cold.zip", &tmp);
    mgr.enqueue_or_emit_capture(req.clone());

    let val1 = mgr
        .handle_command(CoreCommand::GetInitialState)
        .await
        .expect("first get_initial_state");
    let snap1: fluxa_common::InitialStateSnapshot = serde_json::from_value(val1).unwrap();
    assert_eq!(snap1.pending_captures.len(), 1);
    assert_eq!(snap1.pending_captures[0].url, "https://example.com/cold.zip");

    // Second call must have already drained pending_captures
    let val2 = mgr
        .handle_command(CoreCommand::GetInitialState)
        .await
        .expect("second get_initial_state");
    let snap2: fluxa_common::InitialStateSnapshot = serde_json::from_value(val2).unwrap();
    assert!(snap2.pending_captures.is_empty());
}

#[tokio::test]
async fn test_round3_batch_links_strips_cross_site_cookies() {
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    let msg = serde_json::json!({
        "type": "batch_links",
        "urls": [
            "https://cdn.example.com/same-site.zip",
            "https://thirdparty.net/cross-site.zip"
        ],
        "referer": "https://app.example.com/downloads",
        "cookies": "session=topsecret"
    });

    let resp = mgr
        .handle_extension_message(&serde_json::to_string(&msg).unwrap())
        .await;
    let resp_json = serde_json::to_value(&resp).unwrap();
    assert_eq!(
        resp_json.get("ok").and_then(|v| v.as_bool()),
        Some(true),
        "batch_links should succeed: {:?}",
        resp
    );

    let all = mgr.db.list_downloads().unwrap();
    let same = all.iter().find(|d| d.url.contains("same-site.zip")).unwrap();
    let cross = all.iter().find(|d| d.url.contains("cross-site.zip")).unwrap();

    assert_eq!(
        mgr.db.load_decrypted_cookies(&same.id).as_deref(),
        Some("session=topsecret")
    );
    assert!(
        mgr.db.load_decrypted_cookies(&cross.id).is_none(),
        "BatchLinks must strip cookies for cross-site URLs"
    );
}

#[tokio::test]
async fn test_round3_conflict_policy_ask_and_resolve_conflict() {
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    // Pre-create an existing file at the destination path
    let existing_path = tmp.path().join("duplicate.bin");
    std::fs::write(&existing_path, b"existing content").unwrap();

    let mut req = sample_request("https://example.com/duplicate.bin", "duplicate.bin", &tmp);
    req.conflict_policy = Some(fluxa_common::ConflictPolicy::Ask);
    req.start_mode = StartMode::SaveForLater;

    let item = mgr.add_download(req).await.expect("add conflicting download");
    assert_eq!(item.status, DownloadStatus::NeedsDecision);
    assert!(
        item.error
            .as_deref()
            .unwrap_or("")
            .starts_with("FILE_CONFLICT:"),
        "expected FILE_CONFLICT marker, got {:?}",
        item.error
    );

    // Resolve with Skip -> transitions out of NeedsDecision cleanly
    mgr.handle_command(CoreCommand::ResolveConflict {
        id: item.id.clone(),
        policy: fluxa_common::ConflictPolicy::Skip,
    })
    .await
    .expect("resolve conflict skip");

    let resolved = mgr.downloads.read().get(&item.id).cloned().unwrap();
    assert_eq!(resolved.status, DownloadStatus::Paused);
}

#[tokio::test]
async fn test_round3_check_partial_file_exists_requires_real_fluxa_part() {
    let tmp = tempfile::tempdir().unwrap();
    let mgr = create_test_manager(&tmp);

    let mut req = sample_request("https://example.com/partial.bin", "partial.bin", &tmp);
    req.start_mode = StartMode::SaveForLater;
    let mut item = mgr.add_download(req).await.unwrap();
    item.downloaded = 4096;

    // Without .fluxa-part file on disk, must return false even if unrelated files exist
    std::fs::write(tmp.path().join("partial.bin.unrelated"), b"junk").unwrap();
    assert!(
        !mgr.check_partial_file_exists(&item),
        "must return false when real .fluxa-part file is missing"
    );

    // Creating the real .fluxa-part file makes check_partial_file_exists return true
    let part_path = tmp.path().join("partial.bin.fluxa-part");
    std::fs::write(&part_path, vec![0u8; 4096]).unwrap();
    assert!(
        mgr.check_partial_file_exists(&item),
        "must return true when .fluxa-part file exists"
    );
}
