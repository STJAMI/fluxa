import React, { useMemo } from 'react';
import { SegmentView } from '../../lib/types.gen';

interface SegmentMapMiniProps {
  segments: SegmentView[];
  totalSize?: number | null;
  className?: string;
}

export const SegmentMapMini: React.FC<SegmentMapMiniProps> = ({
  segments,
  totalSize,
  className = '',
}) => {
  // If no segments or size, return null
  if (!segments || segments.length === 0 || !totalSize || totalSize <= 0) {
    return null;
  }

  // Calculate normalized segments
  const renderedSegments = useMemo(() => {
    return segments.map((seg) => {
      const segLength = seg.end - seg.start + 1;
      const leftPct = (seg.start / totalSize) * 100;
      const widthPct = Math.max(0.5, (segLength / totalSize) * 100);
      const downloadedRatio = segLength > 0 ? Math.min(1, seg.downloaded / segLength) : 0;
      const downloadedWidthPct = widthPct * downloadedRatio;

      return {
        idx: seg.idx,
        leftPct,
        widthPct,
        downloadedWidthPct,
        active: seg.active,
      };
    });
  }, [segments, totalSize]);

  return (
    <div
      className={`relative w-full h-1.5 bg-surface rounded-full overflow-hidden border border-border/40 ${className}`}
      title={`${segments.length} active connection segments`}
    >
      {renderedSegments.map((seg) => (
        <React.Fragment key={seg.idx}>
          {/* Segment track background */}
          <div
            className="absolute top-0 bottom-0 bg-surface-active"
            style={{
              left: `${seg.leftPct}%`,
              width: `${seg.widthPct}%`,
            }}
          />
          {/* Downloaded part */}
          <div
            className={`absolute top-0 bottom-0 transition-all duration-150 ${
              seg.active
                ? 'bg-gradient-accent shadow-sm'
                : 'bg-accent-primary/60'
            }`}
            style={{
              left: `${seg.leftPct}%`,
              width: `${seg.downloadedWidthPct}%`,
            }}
          />
        </React.Fragment>
      ))}
    </div>
  );
};
