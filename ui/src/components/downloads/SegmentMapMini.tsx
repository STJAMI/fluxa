import React, { useRef, useEffect, useCallback } from 'react';
import { SegmentView } from '../../lib/types.gen';

interface SegmentMapMiniProps {
  segments: SegmentView[];
  totalSize?: number | null;
  className?: string;
}

// Canvas-based segment map: replaces the DOM grid of divs with a single
// <canvas> element. All lanes are drawn in one pass with no extra DOM nodes,
// which eliminates per-lane layout and paint work.
//
// Redraws are throttled: we only repaint when the segments prop actually
// changes (via a shallow array reference check in useEffect). The rAF-batched
// store update already ensures this happens at most once per frame.
export const SegmentMapMini: React.FC<SegmentMapMiniProps> = React.memo(
  ({ segments, className = '' }) => {
    const canvasRef = useRef<HTMLCanvasElement>(null);

    // CSS token colours — read once at mount, they don't change per-frame.
    const drawSegments = useCallback(
      (canvas: HTMLCanvasElement, segs: SegmentView[]) => {
        const ctx = canvas.getContext('2d');
        if (!ctx) return;

        const dpr = window.devicePixelRatio || 1;
        const cssW = canvas.clientWidth;
        const cssH = canvas.clientHeight;
        // Guard against zero-size (not yet laid out).
        if (cssW === 0 || cssH === 0) return;

        // Resize backing store only when necessary.
        const targetW = Math.round(cssW * dpr);
        const targetH = Math.round(cssH * dpr);
        if (canvas.width !== targetW || canvas.height !== targetH) {
          canvas.width = targetW;
          canvas.height = targetH;
        }
        ctx.scale(dpr, dpr);

        ctx.clearRect(0, 0, cssW, cssH);

        const visible = segs.slice(0, 8);
        const count = visible.length;
        if (count === 0) return;

        const gap = 2; // px between lanes
        const laneH = 2; // px per lane height
        const totalGaps = (count - 1) * gap;
        const laneW = (cssW - totalGaps) / count;

        // Read CSS custom properties for colours (falls back to hardcoded).
        const root = getComputedStyle(document.documentElement);
        const accent = root.getPropertyValue('--accent-primary').trim() || '#9D80FF';
        const success = root.getPropertyValue('--success').trim() || '#34D399';
        const inactive = root.getPropertyValue('--glass-surface-active').trim() || 'rgba(40,48,72,0.95)';
        const accentSec = root.getPropertyValue('--accent-secondary').trim() || '#22D3EE';

        for (let i = 0; i < count; i++) {
          const seg = visible[i];
          const x = i * (laneW + gap);
          const segLen = seg.end - seg.start + 1;
          const pct = segLen > 0 ? Math.min(1, seg.downloaded / segLen) : 0;

          // Track background
          ctx.fillStyle = inactive;
          ctx.beginPath();
          if (ctx.roundRect) {
            ctx.roundRect(x, 0, laneW, laneH, laneH / 2);
          } else {
            ctx.rect(x, 0, laneW, laneH);
          }
          ctx.fill();

          // Fill
          if (pct > 0) {
            if (seg.active) {
              // Gradient for active lane
              const grad = ctx.createLinearGradient(x, 0, x + laneW * pct, 0);
              grad.addColorStop(0, accent);
              grad.addColorStop(1, accentSec);
              ctx.fillStyle = grad;
            } else if (pct >= 1) {
              ctx.fillStyle = success;
            } else {
              ctx.fillStyle = accent + '66'; // 40% opacity
            }
            ctx.beginPath();
            if (ctx.roundRect) {
              ctx.roundRect(x, 0, laneW * pct, laneH, laneH / 2);
            } else {
              ctx.rect(x, 0, laneW * pct, laneH);
            }
            ctx.fill();
          }
        }

        // Reset transform for next draw
        ctx.setTransform(1, 0, 0, 1, 0, 0);
      },
      []
    );

    useEffect(() => {
      const canvas = canvasRef.current;
      if (!canvas || !segments || segments.length === 0) return;
      drawSegments(canvas, segments);
    }, [segments, drawSegments]);

    if (!segments || segments.length === 0) return null;

    const count = Math.min(segments.length, 8);
    const gap = 2;
    // 8 lanes × 1fr + 7 × 2px gaps ≈ full width, 2px tall
    const minWidth = count * 8 + (count - 1) * gap;

    return (
      <canvas
        ref={canvasRef}
        className={`block w-full ${className}`}
        style={{ height: '2px', minWidth: `${minWidth}px` }}
        title={`${segments.length} parallel connection lanes`}
        aria-hidden="true"
      />
    );
  }
);
