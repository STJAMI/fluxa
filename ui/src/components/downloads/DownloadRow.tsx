import React, { useState } from 'react';
import {
  Archive,
  FileText,
  Music,
  Film,
  Binary,
  Layers,
  Folder,
  Play,
  Pause,
  FolderOpen,
  Info,
  Trash2,
  AlertCircle,
  CheckCircle2,
} from 'lucide-react';
import { DownloadItem } from '../../lib/types.gen';
import { formatBytes, formatSpeed, formatEta, formatPercent } from '../../lib/formatters';
import { SegmentMapMini } from './SegmentMapMini';
import { ContextMenu } from './ContextMenu';
import { coreClient } from '../../lib/coreClient';

interface DownloadRowProps {
  item: DownloadItem;
  selected: boolean;
  compact: boolean;
  onSelect: (e: React.MouseEvent) => void;
  onOpenDrawer: (id: string) => void;
  onPause: (id: string) => void;
  onResume: (id: string) => void;
  onRetry: (id: string) => void;
  onDelete: (id: string, deleteDisk: boolean) => void;
}

export const DownloadRow: React.FC<DownloadRowProps> = React.memo(
  ({
    item,
    selected,
    compact,
    onSelect,
    onOpenDrawer,
    onPause,
    onResume,
    onRetry,
    onDelete,
  }) => {
    const [contextMenuPos, setContextMenuPos] = useState<{ x: number; y: number } | null>(null);

    const percent = formatPercent(item.downloaded, item.size);

    const handleContextMenu = (e: React.MouseEvent) => {
      e.preventDefault();
      e.stopPropagation();
      setContextMenuPos({ x: e.clientX, y: e.clientY });
    };

    const handleDoubleClick = async () => {
      if (item.status === 'completed') {
        const fullPath = `${item.dir}\\${item.file_name}`;
        await coreClient.openFile(fullPath);
      } else if (item.status === 'downloading') {
        onPause(item.id);
      } else if (item.status === 'paused' || item.status === 'queued') {
        onResume(item.id);
      } else if (item.status === 'failed') {
        onRetry(item.id);
      }
    };

    const handleOpenFolder = async (e: React.MouseEvent) => {
      e.stopPropagation();
      await coreClient.revealInFolder(item.dir);
    };

    const getFileIcon = (catId: string) => {
      const iconClass = compact ? 'w-4 h-4 shrink-0' : 'w-5 h-5 shrink-0';
      switch (catId) {
        case 'cat-compressed': return <Archive className={`${iconClass} text-amber-400`} />;
        case 'cat-documents': return <FileText className={`${iconClass} text-blue-400`} />;
        case 'cat-music': return <Music className={`${iconClass} text-pink-400`} />;
        case 'cat-video': return <Film className={`${iconClass} text-purple-400`} />;
        case 'cat-programs': return <Binary className={`${iconClass} text-emerald-400`} />;
        case 'cat-torrents': return <Layers className={`${iconClass} text-cyan-400`} />;
        default: return <Folder className={`${iconClass} text-content-muted`} />;
      }
    };

    const getHostName = (url: string) => {
      try {
        return new URL(url).hostname;
      } catch {
        return 'direct';
      }
    };

    return (
      <>
        <div
          data-testid={`download-row-${item.id}`}
          onClick={onSelect}
          onDoubleClick={handleDoubleClick}
          onContextMenu={handleContextMenu}
          className={`group relative flex items-center border-b border-border/60 transition-colors cursor-pointer select-none ${
            compact ? 'h-10 px-3 text-xs' : 'h-16 px-4 text-xs'
          } ${
            selected
              ? 'bg-accent-primary/10 border-accent-primary/30'
              : 'hover:bg-surface-hover'
          }`}
        >
          {/* Left Selection Marker */}
          {selected && (
            <div className="absolute left-0 top-0 bottom-0 w-1 bg-accent-primary rounded-r" />
          )}

          {/* Icon & File Info */}
          <div className="flex items-center gap-3 w-1/3 min-w-[220px] max-w-sm truncate pr-2">
            <div className="p-1 rounded-control bg-surface border border-border shrink-0">
              {getFileIcon(item.category_id)}
            </div>

            <div className="flex flex-col truncate leading-tight">
              <span
                className="font-medium text-content-primary truncate hover:text-accent-primary transition-colors"
                title={item.file_name}
              >
                {item.file_name}
              </span>
              {!compact && (
                <div className="flex items-center gap-2 text-[11px] text-content-muted mt-0.5">
                  <span className="truncate">{getHostName(item.url)}</span>
                  {item.error && (
                    <span className="text-status-error flex items-center gap-0.5 truncate" title={item.error}>
                      <AlertCircle className="w-3 h-3 shrink-0" />
                      <span className="truncate">{item.error}</span>
                    </span>
                  )}
                </div>
              )}
            </div>
          </div>

          {/* Progress & Segment Map Column */}
          <div className="flex-1 flex flex-col justify-center px-4 max-w-md">
            <div className="flex items-center justify-between text-[11px] mb-1 leading-none">
              <span className="font-mono font-medium tabular-nums text-content-primary">
                {percent}%
              </span>
              <span className="font-mono tabular-nums text-content-muted text-[10px]">
                {formatBytes(item.downloaded)} of {formatBytes(item.size)}
              </span>
            </div>

            {/* Gradient Progress Bar */}
            <div className="relative w-full h-2 bg-surface rounded-full overflow-hidden border border-border/40">
              <div
                className={`h-full transition-all duration-200 rounded-full relative overflow-hidden ${
                  item.status === 'completed'
                    ? 'bg-status-success'
                    : item.status === 'failed'
                    ? 'bg-status-error'
                    : item.status === 'paused'
                    ? 'bg-status-warning'
                    : 'bg-gradient-progress shadow-[0_0_8px_rgba(34,211,238,0.4)]'
                }`}
                style={{ width: `${percent}%` }}
              >
                {item.status === 'downloading' && (
                  <div className="absolute inset-0 bg-gradient-to-r from-transparent via-white/30 to-transparent animate-shimmer" />
                )}
              </div>
            </div>

            {/* Miniature IDM Segment Map */}
            {!compact && item.status === 'downloading' && item.segments && item.segments.length > 0 && (
              <div className="mt-1">
                <SegmentMapMini segments={item.segments} totalSize={item.size} />
              </div>
            )}
          </div>

          {/* Speed & ETA Column */}
          <div
            data-testid="status-badge"
            className="flex items-center gap-3 justify-end w-48 shrink-0 pr-3 font-mono text-[11px] tabular-nums"
          >
            {item.status === 'downloading' ? (
              <div className="flex items-center gap-2">
                <svg className="w-5 h-3 text-accent-secondary shrink-0 stroke-current opacity-80" viewBox="0 0 24 12" fill="none">
                  <path d="M1 9 L6 7 L11 10 L16 3 L20 6 L23 1" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
                </svg>
                <div className="flex items-center gap-2.5">
                  <span className="text-accent-secondary font-semibold">
                    {formatSpeed(item.speed_bps)}
                  </span>
                  <span className="text-content-muted">
                    {formatEta(item.eta_secs)}
                  </span>
                </div>
              </div>
            ) : item.status === 'completed' ? (
              <span className="text-status-success font-medium flex items-center gap-1">
                <CheckCircle2 className="w-3.5 h-3.5" />
                <span>Done</span>
              </span>
            ) : item.status === 'paused' ? (
              <span className="text-status-warning font-medium">Paused</span>
            ) : item.status === 'failed' ? (
              <span className="text-status-error font-medium">Failed</span>
            ) : (
              <span className="text-content-muted">Queued</span>
            )}
          </div>

          {/* Hover Actions */}
          <div className="flex items-center gap-1 opacity-0 group-hover:opacity-100 transition-opacity shrink-0">
            {item.status === 'downloading' ? (
              <button
                data-testid="pause-button"
                onClick={(e) => {
                  e.stopPropagation();
                  onPause(item.id);
                }}
                className="glass-btn h-7 w-7 p-0 rounded-control text-content-secondary hover:text-status-warning hover:bg-status-warning/10"
                title="Pause"
              >
                <Pause className="w-3.5 h-3.5" />
              </button>
            ) : item.status === 'completed' ? (
              <button
                data-testid="folder-button"
                onClick={handleOpenFolder}
                className="glass-btn h-7 w-7 p-0 rounded-control text-content-secondary hover:text-accent-primary hover:bg-surface-hover"
                title="Open Folder"
              >
                <FolderOpen className="w-3.5 h-3.5" />
              </button>
            ) : (
              <button
                data-testid="resume-button"
                onClick={(e) => {
                  e.stopPropagation();
                  item.status === 'failed' ? onRetry(item.id) : onResume(item.id);
                }}
                className="glass-btn h-7 w-7 p-0 rounded-control text-content-secondary hover:text-status-success hover:bg-status-success/10"
                title="Resume / Retry"
              >
                <Play className="w-3.5 h-3.5" />
              </button>
            )}

            <button
              data-testid="details-button"
              onClick={(e) => {
                e.stopPropagation();
                onOpenDrawer(item.id);
              }}
              className="glass-btn h-7 w-7 p-0 rounded-control text-content-secondary hover:text-content-primary hover:bg-surface-hover"
              title="Details & Properties"
            >
              <Info className="w-3.5 h-3.5" />
            </button>

            <button
              data-testid="delete-button"
              onClick={(e) => {
                e.stopPropagation();
                onDelete(item.id, false);
              }}
              className="glass-btn h-7 w-7 p-0 rounded-control text-content-secondary hover:text-status-error hover:bg-status-error/10"
              title="Delete from list"
            >
              <Trash2 className="w-3.5 h-3.5" />
            </button>
          </div>
        </div>

        {/* Context Menu */}
        {contextMenuPos && (
          <ContextMenu
            x={contextMenuPos.x}
            y={contextMenuPos.y}
            item={item}
            onClose={() => setContextMenuPos(null)}
            onOpenDrawer={onOpenDrawer}
            onPause={onPause}
            onResume={onResume}
            onRetry={onRetry}
            onDelete={onDelete}
          />
        )}
      </>
    );
  }
);
