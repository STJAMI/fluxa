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
// CSS token colours — cached outside render loop to avoid forced style recalculations
let cachedColors: {
  theme: string;
  accent: string;
  success: string;
  inactive: string;
  accentSec: string;
} | null = null;

function getThemeColors() {
  if (typeof document === 'undefined') {
    return {
      theme: 'dark',
      accent: '#9D80FF',
      success: '#34D399',
      inactive: 'rgba(40,48,72,0.95)',
      accentSec: '#22D3EE',
    };
  }
  const currentTheme = document.documentElement.getAttribute('data-theme') || 'dark';
  if (!cachedColors || cachedColors.theme !== currentTheme) {
    const root = getComputedStyle(document.documentElement);
    cachedColors = {
      theme: currentTheme,
      accent: root.getPropertyValue('--accent-primary').trim() || '#9D80FF',
      success: root.getPropertyValue('--success').trim() || '#34D399',
      inactive: root.getPropertyValue('--glass-surface-active').trim() || 'rgba(40,48,72,0.95)',
      accentSec: root.getPropertyValue('--accent-secondary').trim() || '#22D3EE',
    };
  }
  return cachedColors;
}

export const SegmentMapMini: React.FC<SegmentMapMiniProps> = React.memo(
  ({ segments, className = '' }) => {
    const canvasRef = useRef<HTMLCanvasElement>(null);
    const widthRef = useRef(0);

    const drawSegments = useCallback(
      (canvas: HTMLCanvasElement, segs: SegmentView[], explicitWidth?: number) => {
        const ctx = canvas.getContext('2d');
        if (!ctx) return;

        const dpr = window.devicePixelRatio || 1;
        const cssW = explicitWidth || widthRef.current || canvas.clientWidth;
        if (cssW === 0) return;
        widthRef.current = cssW;

        const cssH = 2; // fixed height in CSS: style={{ height: '2px' }}

        // Resize backing store only when necessary.
        const targetW = Math.round(cssW * dpr);
        const targetH = Math.round(cssH * dpr);
        if (canvas.width !== targetW || canvas.height !== targetH) {
          canvas.width = targetW;
          canvas.height = targetH;
        }
        ctx.setTransform(dpr, 0, 0, dpr, 0, 0);

        ctx.clearRect(0, 0, cssW, cssH);

        const visible = segs.slice(0, 8);
        const count = visible.length;
        if (count === 0) return;

        const gap = 2; // px between lanes
        const laneH = 2; // px per lane height
        const totalGaps = (count - 1) * gap;
        const laneW = (cssW - totalGaps) / count;

        const colors = getThemeColors();
        const accent = colors.accent;
        const success = colors.success;
        const inactive = colors.inactive;
        const accentSec = colors.accentSec;

        // Gradient for active lanes (one gradient per canvas width)
        const grad = ctx.createLinearGradient(0, 0, cssW, 0);
        grad.addColorStop(0, accent);
        grad.addColorStop(1, accentSec);

        for (let i = 0; i < count; i++) {
          const seg = visible[i];
          const x = i * (laneW + gap);
          const segLen = seg.end - seg.start + 1;
          const pct = segLen > 0 ? Math.min(1, seg.downloaded / segLen) : 0;

          // Track background
          ctx.fillStyle = inactive;
          ctx.fillRect(x, 0, laneW, laneH);

          // Fill
          if (pct > 0) {
            if (seg.active) {
              ctx.fillStyle = grad;
            } else if (pct >= 1) {
              ctx.fillStyle = success;
            } else {
              ctx.fillStyle = accent + '66'; // 40% opacity
            }
            ctx.fillRect(x, 0, laneW * pct, laneH);
          }
        }

        // Reset transform for next draw
        ctx.setTransform(1, 0, 0, 1, 0, 0);
      },
      []
    );

    const segmentsRef = useRef(segments);
    segmentsRef.current = segments;

    useEffect(() => {
      const canvas = canvasRef.current;
      if (!canvas || !segments || segments.length === 0) return;
      drawSegments(canvas, segments);
    }, [segments, drawSegments]);

    useEffect(() => {
      const canvas = canvasRef.current;
      if (!canvas || typeof ResizeObserver === 'undefined') return;
      const observer = new ResizeObserver((entries) => {
        const entry = entries[0];
        const nextW = entry?.contentRect?.width ?? canvas.clientWidth;
        if (nextW > 0 && Math.abs(nextW - widthRef.current) >= 1) {
          widthRef.current = nextW;
          if (segmentsRef.current && segmentsRef.current.length > 0) {
            drawSegments(canvas, segmentsRef.current, nextW);
          }
        }
      });
      observer.observe(canvas);
      return () => observer.disconnect();
    }, [drawSegments]);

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
