//! 4–10 Hz compact progress diff batcher.
//! Blueprint §3 & §16: "Progress events are batched at 4 to 10 Hz and sent as compact diffs,
//! not per chunk, to keep the UI smooth."

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use chrono::Utc;
use fluxa_common::{CoreEvent, DownloadId, DownloadStatus, ProgressBatchPayload, ProgressDiff};
use parking_lot::Mutex;

#[derive(Default)]
struct BatcherInner {
    pending: BTreeMap<DownloadId, ProgressDiff>,
    active_speeds: BTreeMap<DownloadId, u64>,
    last_active_count: usize,
    last_global_speed: u64,
    removed_tombstones: BTreeSet<DownloadId>,
}

#[derive(Default, Clone)]
pub struct EventBatcher {
    inner: Arc<Mutex<BatcherInner>>,
}

impl EventBatcher {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records or updates the latest progress diff for `diff.id`.
    /// Never emits directly on chunk boundaries.
    /// Non-downloading statuses always have speed 0 and None eta.
    /// A worker-path update cannot replace a nonzero speed with 0 while Downloading.
    pub fn record_diff(&self, mut diff: ProgressDiff) {
        if diff.status != DownloadStatus::Downloading {
            diff.speed_bps = 0;
            diff.eta_secs = None;
        }

        let mut inner = self.inner.lock();
        if inner.removed_tombstones.contains(&diff.id) {
            return;
        }
        if let Some(existing) = inner.pending.get_mut(&diff.id) {
            // Within the same batch window, a zero-speed worker byte-flush must not clobber a
            // nonzero speed reported by the ticker, while `active_speeds` stays in sync.
            let preserved_speed = if diff.speed_bps == 0
                && diff.status == DownloadStatus::Downloading
                && existing.speed_bps > 0
            {
                existing.speed_bps
            } else {
                diff.speed_bps
            };
            let preserved_eta = if diff.eta_secs.is_none()
                && diff.status == DownloadStatus::Downloading
                && preserved_speed > 0
            {
                existing.eta_secs
            } else {
                diff.eta_secs
            };
            existing.revision = diff.revision;
            existing.downloaded = diff.downloaded;
            existing.size = diff.size.or(existing.size);
            existing.speed_bps = preserved_speed;
            existing.eta_secs = preserved_eta;
            existing.status = diff.status;
            existing.error = diff.error;
            existing.segments = diff.segments;
            existing.upload_speed_bps = diff.upload_speed_bps.or(existing.upload_speed_bps);
            existing.peers = diff.peers.or(existing.peers);

            if diff.status == DownloadStatus::Downloading {
                inner.active_speeds.insert(diff.id.clone(), preserved_speed);
            } else {
                inner.active_speeds.remove(&diff.id);
            }
        } else {
            if diff.status == DownloadStatus::Downloading {
                // Keep row speed and global active_speeds synchronized; genuine 0 B/s stall ticks
                // properly decay active_speeds instead of freezing global speed forever.
                inner.active_speeds.insert(diff.id.clone(), diff.speed_bps);
            } else {
                inner.active_speeds.remove(&diff.id);
            }
            inner.pending.insert(diff.id.clone(), diff);
        }
    }

    /// Removes a download from both pending diffs and active download tracking,
    /// and records it in removed_tombstones so trailing callbacks cannot re-insert it.
    pub fn remove_download(&self, id: &DownloadId) {
        let mut inner = self.inner.lock();
        inner.pending.remove(id);
        inner.active_speeds.remove(id);
        inner.removed_tombstones.insert(id.clone());
    }

    /// Clears any removal tombstone for an id (e.g. when a download is re-added).
    pub fn unremove_download(&self, id: &DownloadId) {
        let mut inner = self.inner.lock();
        inner.removed_tombstones.remove(id);
    }

    /// Flushes all pending diffs into a single `CoreEvent::ProgressBatch`.
    /// When actively downloading items transitions from nonzero to zero,
    /// emits exactly one ProgressBatch with global_speed_bps = 0 and active_count = 0.
    /// Returns None when idle afterwards (no spam).
    pub fn flush_batch(&self) -> Option<CoreEvent> {
        let mut inner = self.inner.lock();

        if inner.pending.is_empty() {
            if inner.active_speeds.is_empty()
                && (inner.last_active_count > 0 || inner.last_global_speed > 0)
            {
                inner.last_active_count = 0;
                inner.last_global_speed = 0;
                return Some(CoreEvent::ProgressBatch(ProgressBatchPayload {
                    timestamp_ms: Utc::now().timestamp_millis(),
                    global_speed_bps: 0,
                    active_count: 0,
                    diffs: Vec::new(),
                }));
            }
            return None;
        }

        let diffs: Vec<ProgressDiff> = inner.pending.values().cloned().collect();
        inner.pending.clear();

        let global_speed_bps: u64 = inner.active_speeds.values().copied().sum();
        let active_count = inner.active_speeds.len();

        inner.last_active_count = active_count;
        inner.last_global_speed = global_speed_bps;

        Some(CoreEvent::ProgressBatch(ProgressBatchPayload {
            timestamp_ms: Utc::now().timestamp_millis(),
            global_speed_bps,
            active_count,
            diffs,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coalesces_hundreds_of_chunk_updates_into_single_diff() {
        let batcher = EventBatcher::new();
        for i in 1..=500u64 {
            batcher.record_diff(ProgressDiff {
                id: "dl-1".into(),
                revision: i,
                downloaded: i * 1024,
                size: Some(1_048_576),
                speed_bps: 10_000_000,
                eta_secs: Some(10),
                status: DownloadStatus::Downloading,
                error: None,
                segments: Vec::new(),
                upload_speed_bps: None,
                peers: None,
            });
        }

        let Some(CoreEvent::ProgressBatch(batch)) = batcher.flush_batch() else {
            panic!("expected ProgressBatch");
        };
        assert_eq!(batch.diffs.len(), 1);
        assert_eq!(batch.diffs[0].downloaded, 500 * 1024);
        assert_eq!(batch.global_speed_bps, 10_000_000);
        assert!(batcher.flush_batch().is_none());
    }

    #[test]
    fn non_downloading_diff_is_never_speed_preserved() {
        let batcher = EventBatcher::new();
        // Record initial active downloading diff
        batcher.record_diff(ProgressDiff {
            id: "dl-1".into(),
            revision: 1,
            downloaded: 100_000,
            size: Some(1_000_000),
            speed_bps: 2_000_000,
            eta_secs: Some(10),
            status: DownloadStatus::Downloading,
            error: None,
            segments: Vec::new(),
            upload_speed_bps: None,
            peers: None,
        });

        // Record a non-downloading diff for the same download with nonzero speed/eta
        batcher.record_diff(ProgressDiff {
            id: "dl-1".into(),
            revision: 2,
            downloaded: 100_000,
            size: Some(1_000_000),
            speed_bps: 500_000,
            eta_secs: Some(5),
            status: DownloadStatus::Paused,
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
        assert_eq!(diff.speed_bps, 0, "non-downloading diff must have 0 speed");
        assert_eq!(diff.eta_secs, None, "non-downloading diff must have None eta");

        // Record a fresh non-downloading diff (no prior existing diff) with nonzero speed/eta
        batcher.record_diff(ProgressDiff {
            id: "dl-2".into(),
            revision: 1,
            downloaded: 500_000,
            size: Some(500_000),
            speed_bps: 1_000_000,
            eta_secs: Some(2),
            status: DownloadStatus::Completed,
            error: None,
            segments: Vec::new(),
            upload_speed_bps: None,
            peers: None,
        });

        let Some(CoreEvent::ProgressBatch(batch2)) = batcher.flush_batch() else {
            panic!("expected ProgressBatch");
        };
        assert_eq!(batch2.diffs.len(), 1);
        let diff2 = &batch2.diffs[0];
        assert_eq!(diff2.speed_bps, 0, "completed diff must have 0 speed");
        assert_eq!(diff2.eta_secs, None, "completed diff must have None eta");
    }

    #[test]
    fn emits_zero_batch_when_active_downloads_transition_to_zero() {
        let batcher = EventBatcher::new();
        // 1. Download active
        batcher.record_diff(ProgressDiff {
            id: "dl-1".into(),
            revision: 1,
            downloaded: 100_000,
            size: Some(1_000_000),
            speed_bps: 2_000_000,
            eta_secs: Some(10),
            status: DownloadStatus::Downloading,
            error: None,
            segments: Vec::new(),
            upload_speed_bps: None,
            peers: None,
        });
        let Some(CoreEvent::ProgressBatch(batch)) = batcher.flush_batch() else {
            panic!("expected ProgressBatch");
        };
        assert_eq!(batch.global_speed_bps, 2_000_000);
        assert_eq!(batch.active_count, 1);

        // 2. Active download transitions to zero (e.g. cancelled/removed via remove_download)
        batcher.remove_download(&"dl-1".into());

        // flush_batch must emit exactly one zero batch!
        let Some(CoreEvent::ProgressBatch(zero_batch)) = batcher.flush_batch() else {
            panic!("must emit zero-speed batch when transitioning to zero active downloads");
        };
        assert_eq!(zero_batch.global_speed_bps, 0);
        assert_eq!(zero_batch.active_count, 0);
        assert!(zero_batch.diffs.is_empty());

        // 3. Idle afterwards: must return None (no spam)
        assert!(batcher.flush_batch().is_none());
        assert!(batcher.flush_batch().is_none());
    }

    #[test]
    fn trailing_diff_after_remove_download_is_ignored() {
        let batcher = EventBatcher::new();
        batcher.record_diff(ProgressDiff {
            id: "dl-1".into(),
            revision: 1,
            downloaded: 100_000,
            size: Some(1_000_000),
            speed_bps: 2_000_000,
            eta_secs: Some(10),
            status: DownloadStatus::Downloading,
            error: None,
            segments: Vec::new(),
            upload_speed_bps: None,
            peers: None,
        });
        let _ = batcher.flush_batch();

        // Download removed
        batcher.remove_download(&"dl-1".into());
        let _ = batcher.flush_batch(); // consumes the zero-speed batch

        // In-flight progress diff arrives after remove_download:
        batcher.record_diff(ProgressDiff {
            id: "dl-1".into(),
            revision: 2,
            downloaded: 200_000,
            size: Some(1_000_000),
            speed_bps: 2_000_000,
            eta_secs: Some(8),
            status: DownloadStatus::Downloading,
            error: None,
            segments: Vec::new(),
            upload_speed_bps: None,
            peers: None,
        });

        // Batcher must NOT resurrect dl-1 or emit a diff for it!
        let trailing = batcher.flush_batch();
        assert!(
            trailing.is_none(),
            "batcher must not resurrect or flush diff for removed download, got {:?}",
            trailing
        );
    }

    #[test]
    fn global_speed_bps_does_not_sawtooth_on_staggered_active_downloads() {
        let batcher = EventBatcher::new();

        // Batch 1: both HTTP (5 MB/s) and Torrent (3 MB/s) report progress
        batcher.record_diff(ProgressDiff {
            id: "dl-http".into(),
            revision: 1,
            downloaded: 500_000,
            size: Some(10_000_000),
            speed_bps: 5_000_000,
            eta_secs: Some(2),
            status: DownloadStatus::Downloading,
            error: None,
            segments: Vec::new(),
            upload_speed_bps: None,
            peers: None,
        });
        batcher.record_diff(ProgressDiff {
            id: "dl-torrent".into(),
            revision: 1,
            downloaded: 300_000,
            size: Some(10_000_000),
            speed_bps: 3_000_000,
            eta_secs: Some(3),
            status: DownloadStatus::Downloading,
            error: None,
            segments: Vec::new(),
            upload_speed_bps: Some(120_000),
            peers: Some(14),
        });
        let Some(CoreEvent::ProgressBatch(b1)) = batcher.flush_batch() else {
            panic!("expected ProgressBatch");
        };
        assert_eq!(b1.active_count, 2);
        assert_eq!(b1.global_speed_bps, 8_000_000);

        // Batch 2 (150ms later): only HTTP ticks while Torrent is between 500ms polls
        batcher.record_diff(ProgressDiff {
            id: "dl-http".into(),
            revision: 2,
            downloaded: 1_250_000,
            size: Some(10_000_000),
            speed_bps: 5_000_000,
            eta_secs: Some(2),
            status: DownloadStatus::Downloading,
            error: None,
            segments: Vec::new(),
            upload_speed_bps: None,
            peers: None,
        });
        let Some(CoreEvent::ProgressBatch(b2)) = batcher.flush_batch() else {
            panic!("expected ProgressBatch");
        };
        assert_eq!(b2.active_count, 2);
        assert_eq!(
            b2.global_speed_bps, 8_000_000,
            "global_speed_bps must sum all active downloads without sawtoothing"
        );

        // Batch 3: Torrent pauses -> global_speed_bps drops to HTTP's 5 MB/s
        batcher.record_diff(ProgressDiff {
            id: "dl-torrent".into(),
            revision: 2,
            downloaded: 300_000,
            size: Some(10_000_000),
            speed_bps: 0,
            eta_secs: None,
            status: DownloadStatus::Paused,
            error: None,
            segments: Vec::new(),
            upload_speed_bps: Some(0),
            peers: Some(0),
        });
        let Some(CoreEvent::ProgressBatch(b3)) = batcher.flush_batch() else {
            panic!("expected ProgressBatch");
        };
        assert_eq!(b3.active_count, 1);
        assert_eq!(b3.global_speed_bps, 5_000_000);
    }
}
