import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render } from '@testing-library/react';
import { SegmentMapMini } from '../components/downloads/SegmentMapMini';
import { SegmentView } from '../lib/types.gen';

describe('SegmentMapMini', () => {
  let fillRectCalls: Array<{ x: number; y: number; w: number; h: number; fillStyle: any }>;
  let clearRectCalls: Array<{ x: number; y: number; w: number; h: number }>;
  let currentFillStyle: any = '#000000';
  let mockContext: any;

  beforeEach(() => {
    fillRectCalls = [];
    clearRectCalls = [];
    currentFillStyle = '#000000';

    mockContext = {
      set fillStyle(val: any) {
        currentFillStyle = val;
      },
      get fillStyle() {
        return currentFillStyle;
      },
      fillRect: vi.fn((x: number, y: number, w: number, h: number) => {
        fillRectCalls.push({ x, y, w, h, fillStyle: currentFillStyle });
      }),
      clearRect: vi.fn((x: number, y: number, w: number, h: number) => {
        clearRectCalls.push({ x, y, w, h });
      }),
      setTransform: vi.fn(),
      scale: vi.fn(),
      beginPath: vi.fn(),
      fill: vi.fn(),
      createLinearGradient: vi.fn(() => ({
        addColorStop: vi.fn(),
      })),
    };

    vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockImplementation((contextId: string) => {
      if (contextId === '2d') return mockContext;
      return null;
    });

    Object.defineProperty(HTMLCanvasElement.prototype, 'clientWidth', {
      configurable: true,
      value: 200,
    });
    Object.defineProperty(HTMLCanvasElement.prototype, 'clientHeight', {
      configurable: true,
      value: 2,
    });
  });

  it('returns null when segments array is empty', () => {
    const { container } = render(<SegmentMapMini segments={[]} />);
    expect(container.firstChild).toBeNull();
  });

  it('renders a canvas with correct title and title attribute for segment count', () => {
    const segments: SegmentView[] = [
      { idx: 0, start: 0, end: 999, downloaded: 500, active: true, speed_bps: 1000 },
      { idx: 1, start: 1000, end: 1999, downloaded: 1000, active: false, speed_bps: 0 },
      { idx: 2, start: 2000, end: 2999, downloaded: 200, active: false, speed_bps: 0 },
      { idx: 3, start: 3000, end: 3999, downloaded: 0, active: false, speed_bps: 0 },
    ];

    const { container } = render(<SegmentMapMini segments={segments} />);
    const canvas = container.querySelector('canvas');
    expect(canvas).toBeInTheDocument();
    expect(canvas).toHaveAttribute('title', '4 parallel connection lanes');
  });

  it('renders the correct filled and active segments on the canvas', () => {
    // 4 segments:
    // 0: Active downloading (50% progress) -> should draw track + active gradient fill
    // 1: Completed (100% progress) -> should draw track + success color fill
    // 2: Partially downloaded but inactive (20% progress) -> should draw track + muted accent fill
    // 3: Unstarted (0% progress) -> should draw track only, no fill
    const segments: SegmentView[] = [
      { idx: 0, start: 0, end: 999, downloaded: 500, active: true, speed_bps: 1_000_000 },
      { idx: 1, start: 1000, end: 1999, downloaded: 1000, active: false, speed_bps: 0 },
      { idx: 2, start: 2000, end: 2999, downloaded: 200, active: false, speed_bps: 0 },
      { idx: 3, start: 3000, end: 3999, downloaded: 0, active: false, speed_bps: 0 },
    ];

    render(<SegmentMapMini segments={segments} />);

    // Must have cleared canvas
    expect(mockContext.clearRect).toHaveBeenCalled();

    // Must set transforms
    expect(mockContext.setTransform).toHaveBeenCalled();

    // Total fillRect calls = 4 (tracks) + 3 (fills for seg 0, 1, 2) = 7
    expect(fillRectCalls.length).toBe(7);

    const cssW = 200;
    const gap = 2;
    const count = 4;
    const totalGaps = (count - 1) * gap;
    const laneW = (cssW - totalGaps) / count; // (200 - 6) / 4 = 48.5 px

    // Segments 0, 1, 2 have 2 calls each (track + fill), Segment 3 has 1 call (track only)
    const seg0Calls = fillRectCalls.filter((c) => Math.abs(c.x - 0) < 0.01);
    expect(seg0Calls.length).toBe(2);
    // seg0 fill width is 50%
    expect(seg0Calls.some((c) => Math.abs(c.w - laneW * 0.5) < 0.01)).toBe(true);

    const seg1X = 1 * (laneW + gap);
    const seg1Calls = fillRectCalls.filter((c) => Math.abs(c.x - seg1X) < 0.01);
    expect(seg1Calls.length).toBe(2);
    // seg1 fill width is 100%
    expect(seg1Calls.some((c) => Math.abs(c.w - laneW * 1.0) < 0.01)).toBe(true);

    const seg2X = 2 * (laneW + gap);
    const seg2Calls = fillRectCalls.filter((c) => Math.abs(c.x - seg2X) < 0.01);
    expect(seg2Calls.length).toBe(2);
    // seg2 fill width is 20%
    expect(seg2Calls.some((c) => Math.abs(c.w - laneW * 0.2) < 0.01)).toBe(true);

    const seg3X = 3 * (laneW + gap);
    const seg3Calls = fillRectCalls.filter((c) => Math.abs(c.x - seg3X) < 0.01);
    // seg3 has 0% downloaded -> only 1 call (track background, no progress fill)
    expect(seg3Calls.length).toBe(1);
    expect(Math.abs(seg3Calls[0].w - laneW) < 0.01).toBe(true);
  });

  it('caps visible segment rendering at 8 segments even when more segments exist', () => {
    const twelveSegments: SegmentView[] = Array.from({ length: 12 }, (_, i) => ({
      idx: i,
      start: i * 1000,
      end: (i + 1) * 1000 - 1,
      downloaded: 500,
      active: true,
      speed_bps: 500_000,
    }));

    render(<SegmentMapMini segments={twelveSegments} />);

    // Should only render 8 lanes (8 track + 8 fills = 16 calls)
    const cssW = 200;
    const gap = 2;
    const count = 8;
    const totalGaps = (count - 1) * gap;
    const laneW = (cssW - totalGaps) / count;

    const trackCalls = fillRectCalls.filter((c) => Math.abs(c.w - laneW) < 0.01);
    expect(trackCalls.length).toBe(8);
  });
});
