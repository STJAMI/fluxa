//! Dynamic segment planner and work-stealing splitter.
//! Blueprint §4.2:
//! - Start with N connections (default 8, user-settable up to 32).
//! - Dynamic re-splitting: when a segment finishes, find the segment with the most bytes
//!   remaining and split it in half; the free worker takes the second half.
//! - Minimum split size 256 KB.

use fluxa_common::{DownloadId, SegmentRecord};

/// Minimum remaining bytes required to split a segment (256 KiB).
pub const MIN_SPLIT_SIZE: u64 = 256 * 1024;
/// Preferred block alignment for segment split points (4 KiB).
pub const BLOCK_ALIGN: u64 = 4096;

/// Plans the initial segment table for a file of `total_size` bytes across up to `max_connections`.
pub fn plan_initial_segments(
    download_id: &DownloadId,
    total_size: u64,
    max_connections: u8,
) -> Vec<SegmentRecord> {
    if total_size == 0 {
        return Vec::new();
    }

    let requested = (max_connections.clamp(1, 32)) as u64;
    // Ensure we don't create segments smaller than MIN_SPLIT_SIZE unless requested == 1.
    let max_by_size = (total_size / MIN_SPLIT_SIZE).max(1);
    let count = requested.min(max_by_size).max(1);

    if count == 1 {
        return vec![SegmentRecord {
            download_id: download_id.clone(),
            idx: 0,
            start: 0,
            end: total_size - 1,
            downloaded: 0,
        }];
    }

    let raw_chunk = total_size / count;
    // Align chunk size to 4 KiB boundaries when large enough.
    let chunk = if raw_chunk >= BLOCK_ALIGN {
        (raw_chunk / BLOCK_ALIGN) * BLOCK_ALIGN
    } else {
        raw_chunk.max(1)
    };

    let mut segments = Vec::with_capacity(count as usize);
    let mut cursor = 0u64;
    for idx in 0..count {
        let start = cursor;
        let end = if idx == count - 1 {
            total_size - 1
        } else {
            (start + chunk - 1).min(total_size - 1)
        };
        segments.push(SegmentRecord {
            download_id: download_id.clone(),
            idx: idx as u32,
            start,
            end,
            downloaded: 0,
        });
        cursor = end + 1;
        if cursor >= total_size {
            break;
        }
    }
    segments
}

/// Attempts to split the segment with the largest remaining byte count in half.
/// Returns `Some(new_segment_idx)` if a split occurred, or `None` if no segment has
/// at least `2 * min_split_size` remaining.
pub fn try_split_largest_segment(
    segments: &mut Vec<SegmentRecord>,
    min_split_size: u64,
) -> Option<u32> {
    let min_split = min_split_size.max(1);
    let (best_pos, best_rem) = segments
        .iter()
        .enumerate()
        .map(|(pos, seg)| (pos, seg.remaining()))
        .max_by_key(|(_, rem)| *rem)?;

    if best_rem < min_split.saturating_mul(2) {
        return None;
    }

    let next_idx = segments.iter().map(|s| s.idx).max().unwrap_or(0) + 1;
    let target = &mut segments[best_pos];
    let unread_start = target.next_offset();
    let old_end = target.end;
    let unread_len = old_end - unread_start + 1;
    let half = unread_len / 2;

    let mut split_point = unread_start + half;
    // Align split_point to 4 KiB boundary if doing so keeps both halves >= min_split.
    if min_split >= BLOCK_ALIGN {
        let aligned = (split_point / BLOCK_ALIGN) * BLOCK_ALIGN;
        if aligned > unread_start
            && (aligned - unread_start) >= min_split
            && (old_end - aligned + 1) >= min_split
        {
            split_point = aligned;
        }
    }

    if split_point <= unread_start || split_point > old_end {
        return None;
    }

    let download_id = target.download_id.clone();
    target.end = split_point - 1;

    let new_seg = SegmentRecord {
        download_id,
        idx: next_idx,
        start: split_point,
        end: old_end,
        downloaded: 0,
    };

    segments.insert(best_pos + 1, new_seg);
    Some(next_idx)
}

/// Validates that a segment table covers `[0..total_size)` with zero gaps and zero overlaps.
pub fn verify_segment_invariants(segments: &[SegmentRecord], total_size: u64) -> Result<(), String> {
    if total_size == 0 {
        if segments.is_empty() {
            return Ok(());
        }
        return Err("Expected empty segments for size 0".into());
    }
    if segments.is_empty() {
        return Err("Segments empty for non-zero file".into());
    }

    let mut sorted = segments.to_vec();
    sorted.sort_by_key(|s| s.start);

    if sorted[0].start != 0 {
        return Err(format!("First segment starts at {}, expected 0", sorted[0].start));
    }

    for (i, seg) in sorted.iter().enumerate() {
        if seg.start > seg.end {
            return Err(format!(
                "Segment {} has inverted bounds {}..={}",
                seg.idx, seg.start, seg.end
            ));
        }
        if seg.downloaded > seg.total_len() {
            return Err(format!(
                "Segment {} downloaded {} > total_len {}",
                seg.idx,
                seg.downloaded,
                seg.total_len()
            ));
        }
        if i > 0 {
            let prev = &sorted[i - 1];
            if prev.end + 1 != seg.start {
                return Err(format!(
                    "Gap or overlap between segment {} (..={}) and segment {} ({}..)",
                    prev.idx, prev.end, seg.idx, seg.start
                ));
            }
        }
    }

    let last_end = sorted.last().unwrap().end;
    if last_end != total_size - 1 {
        return Err(format!(
            "Last segment ends at {}, expected {}",
            last_end,
            total_size - 1
        ));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_plan_covers_exact_range() {
        let id = "dl-1".to_string();
        for size in [
            1u64,
            1024,
            256 * 1024,
            256 * 1024 + 1,
            10 * 1024 * 1024 + 73,
            1_073_741_824,
        ] {
            for conns in [1u8, 2, 4, 8, 16, 32] {
                let segs = plan_initial_segments(&id, size, conns);
                verify_segment_invariants(&segs, size).expect("invariants hold");
            }
        }
    }

    #[test]
    fn min_split_size_256_kib_is_enforced() {
        let id = "dl-minsplit".to_string();
        let mut too_small = vec![SegmentRecord {
            download_id: id.clone(),
            idx: 0,
            start: 0,
            end: (2 * MIN_SPLIT_SIZE) - 2,
            downloaded: 0,
        }];
        assert!(
            try_split_largest_segment(&mut too_small, MIN_SPLIT_SIZE).is_none(),
            "must not split when remaining < 2 * 256 KiB"
        );

        let mut exact = vec![SegmentRecord {
            download_id: id,
            idx: 0,
            start: 0,
            end: (2 * MIN_SPLIT_SIZE) - 1,
            downloaded: 0,
        }];
        let new_idx = try_split_largest_segment(&mut exact, MIN_SPLIT_SIZE)
            .expect("must split when remaining == 2 * 256 KiB");
        assert_eq!(new_idx, 1);
        assert_eq!(exact.len(), 2);
        assert_eq!(exact[0].remaining(), MIN_SPLIT_SIZE);
        assert_eq!(exact[1].remaining(), MIN_SPLIT_SIZE);
        verify_segment_invariants(&exact, 2 * MIN_SPLIT_SIZE).unwrap();
    }

    #[test]
    fn randomized_property_test_dynamic_resplitting_never_creates_gaps_or_overlaps() {
        let id = "dl-prop".to_string();
        let mut rng = fastrand::Rng::with_seed(0xF10A_2026);

        for _trial in 0..250 {
            let total_size = rng.u64(512 * 1024..200 * 1024 * 1024);
            let initial_conns = rng.u8(1..=16);
            let mut segs = plan_initial_segments(&id, total_size, initial_conns);
            verify_segment_invariants(&segs, total_size).unwrap();

            // Simulate interleaved progress and work-stealing splits
            for _step in 0..40 {
                let seg_idx = rng.usize(0..segs.len());
                let rem = segs[seg_idx].remaining();
                if rem > 0 {
                    let advance = rng.u64(1..=rem);
                    segs[seg_idx].downloaded += advance;
                }
                let total_dl_before: u64 = segs.iter().map(|s| s.downloaded).sum();
                let _ = try_split_largest_segment(&mut segs, MIN_SPLIT_SIZE);
                let total_dl_after: u64 = segs.iter().map(|s| s.downloaded).sum();

                assert_eq!(
                    total_dl_before, total_dl_after,
                    "splitting must preserve downloaded byte count"
                );
                verify_segment_invariants(&segs, total_size).unwrap();
            }
        }
    }
}
