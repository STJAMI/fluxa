import { describe, it, expect } from 'vitest';
import { coreClient } from '../lib/coreClient';
import { DownloadItem, SegmentView } from '../lib/types.gen';

describe('SegmentsConsistency', () => {
  it('maintains exact segment byte and speed sums across 10 simulation ticks without premature 100%', async () => {
    expect(coreClient.getSnapshot).toBeDefined();
    expect(coreClient.simulateTick).toBeDefined();

    await coreClient.dispatch('get_initial_state');
    const snapshot = coreClient.getSnapshot!()!;
    const item = snapshot.downloads.find(
      (d: DownloadItem) => d.status === 'downloading' && d.segments && d.segments.length > 0
    );

    expect(item).toBeDefined();
    if (!item) return;

    // Verify initial state
    expect(item.segments.length).toBeGreaterThan(1);
    const initialSumBytes = item.segments.reduce((acc: number, s: SegmentView) => acc + s.downloaded, 0);
    expect(initialSumBytes).toBe(item.downloaded);
    const initialSumSpeed = item.segments.reduce((acc: number, s: SegmentView) => acc + s.speed_bps, 0);
    expect(initialSumSpeed).toBe(item.speed_bps);

    // Verify that not all segments are at 100% initially
    const initiallyIncomplete = item.segments.filter(
      (s: SegmentView) => s.downloaded < s.end - s.start + 1
    );
    expect(initiallyIncomplete.length).toBeGreaterThan(0);

    let prevDownloaded = item.downloaded;

    // Run 10 ticks
    for (let tick = 1; tick <= 10; tick++) {
      coreClient.simulateTick!();

      // Download must still be progressing concurrently
      expect(item.downloaded).toBeGreaterThan(prevDownloaded);
      prevDownloaded = item.downloaded;

      // 1. Not all segments jump to 100% immediately
      const activeSegments = item.segments.filter((s: SegmentView) => s.active);
      expect(activeSegments.length).toBeGreaterThan(0);

      // 2. Exact invariant: sum of segment downloaded bytes must equal item.downloaded
      const totalSegBytes = item.segments.reduce((sum: number, s: SegmentView) => sum + s.downloaded, 0);
      expect(totalSegBytes).toBe(item.downloaded);

      // 3. Exact invariant: sum of segment speed_bps must equal item.speed_bps
      const totalSegSpeed = item.segments.reduce((sum: number, s: SegmentView) => sum + s.speed_bps, 0);
      expect(totalSegSpeed).toBe(item.speed_bps);

      // 4. Verify boundary integrity: each segment downloaded <= segment length
      for (const seg of item.segments) {
        const segCap = seg.end - seg.start + 1;
        expect(seg.downloaded).toBeLessThanOrEqual(segCap);
        expect(seg.downloaded).toBeGreaterThanOrEqual(0);
      }
    }
  });
});

