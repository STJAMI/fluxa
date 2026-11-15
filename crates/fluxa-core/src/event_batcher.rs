//! 4–10 Hz compact progress diff batcher.
//! Blueprint §3 & §16: "Progress events are batched at 4 to 10 Hz and sent as compact diffs,
//! not per chunk, to keep the UI smooth."

use std::collections::BTreeMap;
use std::sync::Arc;

use chrono::Utc;
use fluxa_common::{CoreEvent, DownloadId, DownloadStatus, ProgressBatchPayload, ProgressDiff};
use parking_lot::Mutex;

#[derive(Default, Clone)]
pub struct EventBatcher {
    pending: Arc<Mutex<BTreeMap<DownloadId, ProgressDiff>>>,
}

impl EventBatcher {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records or overwrites the latest progress diff for `diff.id`.
    /// Never emits directly on chunk boundaries.
    pub fn record_diff(&self, diff: ProgressDiff) {
        self.pending.lock().insert(diff.id.clone(), diff);
    }

    /// Flushes all pending diffs into a single `CoreEvent::ProgressBatch` if any diffs exist.
    pub fn flush_batch(&self) -> Option<CoreEvent> {
        let mut guard = self.pending.lock();
        if guard.is_empty() {
            return None;
        }
        let diffs: Vec<ProgressDiff> = guard.values().cloned().collect();
        guard.clear();

        let global_speed_bps: u64 = diffs
            .iter()
            .filter(|d| d.status == DownloadStatus::Downloading)
            .map(|d| d.speed_bps)
            .sum();
        let active_count = diffs
            .iter()
            .filter(|d| d.status == DownloadStatus::Downloading)
            .count();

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
}
