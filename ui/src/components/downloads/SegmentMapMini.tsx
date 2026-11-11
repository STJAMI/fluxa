import React from 'react';
import { SegmentView } from '../../lib/types.gen';

interface SegmentMapMiniProps {
  segments: SegmentView[];
  totalSize?: number | null;
  className?: string;
}

export const SegmentMapMini: React.FC<SegmentMapMiniProps> = ({
  segments,
  className = '',
}) => {
  if (!segments || segments.length === 0) {
    return null;
  }

  // Max 8 visible connection lanes, 2px each
  const visibleSegments = segments.slice(0, 8);

  return (
    <div
      className={`grid gap-1 items-center mt-1 ${className}`}
      style={{ gridTemplateColumns: `repeat(${visibleSegments.length}, minmax(0, 1fr))` }}
      title={`${segments.length} parallel connection lanes`}
    >
      {visibleSegments.map((seg) => {
        const segLen = seg.end - seg.start + 1;
        const pct = segLen > 0 ? Math.min(100, Math.round((seg.downloaded / segLen) * 100)) : 0;

        return (
          <div
            key={seg.idx}
            className="h-[2px] bg-surface-active/80 rounded-full overflow-hidden border border-border/20 relative"
          >
            <div
              className={`h-full transition-all duration-150 rounded-full ${
                seg.active
                  ? 'bg-gradient-accent shadow-[0_0_4px_rgba(34,211,238,0.5)]'
                  : pct >= 100
                  ? 'bg-status-success'
                  : 'bg-accent-primary/40'
              }`}
              style={{ width: `${pct}%` }}
            />
          </div>
        );
      })}
    </div>
  );
};
