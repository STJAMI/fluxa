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
  RefreshCw,
} from 'lucide-react';
import { DownloadItem } from '../../lib/types.gen';
import {
  formatBytes,
  formatSpeed,
  formatEta,
  formatPercent,
  formatErrorMessage,
  joinDownloadPath,
} from '../../lib/formatters';
import { SegmentMapMini } from './SegmentMapMini';
import { ContextMenu } from './ContextMenu';
import { coreClient } from '../../lib/coreClient';
import { useFluxaStore } from '../../store/useFluxaStore';

interface DownloadRowProps {
  item: DownloadItem;
  selected: boolean;
  compact: boolean;
  start?: number;
  size?: number;
  onSelect: (e: React.MouseEvent) => void;
  onOpenDrawer: (id: string) => void;
  onPause: (id: string) => void;
  onResume: (id: string) => void;
  onRetry: (id: string) => void;
  onDelete: (id: string, deleteDisk: boolean) => void;
}

function getHostName(url: string): string {
  const slashSlash = url.indexOf('://');
  const start = slashSlash !== -1 ? slashSlash + 3 : 0;
  const end = url.indexOf('/', start);
  const host = end !== -1 ? url.slice(start, end) : url.slice(start);
  const colon = host.indexOf(':');
  return colon !== -1 ? host.slice(0, colon) : (host || 'direct');
}

const ICON_CACHE: Record<string, React.ReactNode> = {
  'cat-compressed-false': <Archive className="w-5 h-5 shrink-0 text-amber-400" />,
  'cat-compressed-true': <Archive className="w-4 h-4 shrink-0 text-amber-400" />,
  'cat-documents-false': <FileText className="w-5 h-5 shrink-0 text-blue-400" />,
  'cat-documents-true': <FileText className="w-4 h-4 shrink-0 text-blue-400" />,
  'cat-music-false': <Music className="w-5 h-5 shrink-0 text-pink-400" />,
  'cat-music-true': <Music className="w-4 h-4 shrink-0 text-pink-400" />,
  'cat-video-false': <Film className="w-5 h-5 shrink-0 text-purple-400" />,
  'cat-video-true': <Film className="w-4 h-4 shrink-0 text-purple-400" />,
  'cat-programs-false': <Binary className="w-5 h-5 shrink-0 text-emerald-400" />,
  'cat-programs-true': <Binary className="w-4 h-4 shrink-0 text-emerald-400" />,
  'cat-torrents-false': <Layers className="w-5 h-5 shrink-0 text-cyan-400" />,
  'cat-torrents-true': <Layers className="w-4 h-4 shrink-0 text-cyan-400" />,
  'default-false': <Folder className="w-5 h-5 shrink-0 text-content-muted" />,
  'default-true': <Folder className="w-4 h-4 shrink-0 text-content-muted" />,
};

function getFileIcon(catId: string, compact: boolean): React.ReactNode {
  const normalized = catId.replace(/^cat-/, '');
  return ICON_CACHE[`cat-${normalized}-${compact}`] ?? ICON_CACHE[`default-${compact}`];
}

const ICON_PAUSE = <Pause className="w-3.5 h-3.5" />;
const ICON_FOLDER = <FolderOpen className="w-3.5 h-3.5" />;
const ICON_PLAY = <Play className="w-3.5 h-3.5" />;
const ICON_INFO = <Info className="w-3.5 h-3.5" />;
const ICON_TRASH = <Trash2 className="w-3.5 h-3.5" />;
const ICON_REFRESH = <RefreshCw className="w-3.5 h-3.5" />;

const SPARKLINE_ICON = (
  <svg className="w-5 h-3 text-accent-secondary shrink-0 stroke-current opacity-80" viewBox="0 0 24 12" fill="none">
    <path d="M1 9 L6 7 L11 10 L16 3 L20 6 L23 1" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
  </svg>
);

const STATUS_DONE = (
  <span className="text-status-success font-medium flex items-center gap-1">
    <CheckCircle2 className="w-3.5 h-3.5" />
    <span>Done</span>
  </span>
);
const STATUS_PAUSED = <span className="text-status-warning font-medium">Paused</span>;
const STATUS_FAILED = <span className="text-status-error font-medium">Failed</span>;
const STATUS_QUEUED = <span className="text-content-muted">Queued</span>;
const STATUS_RETRYING = <span className="text-status-warning font-medium animate-pulse">Retrying</span>;
const STATUS_LINK_EXPIRED = <span className="text-status-warning font-medium">Link Expired</span>;
const STATUS_PROBING = <span className="text-accent-primary font-medium animate-pulse">Probing...</span>;
const STATUS_MERGING = <span className="text-accent-secondary font-medium animate-pulse">Merging...</span>;
const STATUS_VERIFYING = <span className="text-accent-primary font-medium animate-pulse">Verifying...</span>;
const STATUS_NEEDS_DECISION = <span className="text-status-warning font-medium">Action Needed</span>;

export const DownloadRow: React.FC<DownloadRowProps> = React.memo(
  ({
    item,
    selected,
    compact,
    start,
    size,
    onSelect,
    onOpenDrawer,
    onPause,
    onResume,
    onRetry,
    onDelete,
  }) => {
    const [contextMenuPos, setContextMenuPos] = useState<{ x: number; y: number } | null>(null);

    const isSizeUnknown = item.size === undefined || item.size === null || item.size <= 0;
    const isIndeterminate =
      item.status === 'probing' ||
      item.status === 'merging' ||
      item.status === 'verifying' ||
      (item.status === 'downloading' && isSizeUnknown);
    const percent = item.status === 'completed' ? 100 : formatPercent(item.downloaded, item.size);
    const sizeStr = formatBytes(item.size);
    const downloadedStr = item.status === 'completed' ? sizeStr : formatBytes(item.downloaded);
    const sizeLabel =
      isSizeUnknown && item.status !== 'completed'
        ? item.downloaded > 0
          ? formatBytes(item.downloaded)
          : 'Size unknown'
        : `${downloadedStr} of ${sizeStr}`;
    const percentLabel =
      isSizeUnknown && item.status !== 'completed'
        ? item.status === 'probing' || item.status === 'merging' || item.status === 'verifying'
          ? '…'
          : '—'
        : `${percent}%`;
    const isFileConflict =
      item.status === 'needs_decision' && Boolean(item.error?.startsWith('FILE_CONFLICT:'));

    const handleContextMenu = (e: React.MouseEvent) => {
      e.preventDefault();
      e.stopPropagation();
      const currentSelected = useFluxaStore.getState().selectedIds;
      if (!currentSelected.includes(item.id)) {
        useFluxaStore.getState().selectDownload(item.id, false, false);
      }
      setContextMenuPos({ x: e.clientX, y: e.clientY });
    };

    const handleDoubleClick = async (e: React.MouseEvent) => {
      e.stopPropagation();
      e.preventDefault();
      if (item.status === 'completed') {
        const fullPath = joinDownloadPath(item.dir, item.file_name);
        await coreClient.openFile(fullPath, item.id);
      } else if (item.status === 'downloading' || item.status === 'retrying') {
        onPause(item.id);
      } else if (item.status === 'paused' || item.status === 'queued') {
        onResume(item.id);
      } else if (item.status === 'failed') {
        onRetry(item.id);
      } else if (item.status === 'link_expired') {
        useFluxaStore.getState().openRefreshLinkDialog(item.id, item.file_name, item.url);
      }
    };

    const handleOpenFolder = async (e: React.MouseEvent) => {
      e.stopPropagation();
      e.preventDefault();
      const fullPath = joinDownloadPath(item.dir, item.file_name);
      await coreClient.revealInFolder(fullPath, item.id);
    };

    const handleDragStart = (e: React.DragEvent) => {
      e.dataTransfer.setData('application/fluxa-download-id', item.id);
      e.dataTransfer.setData('text/plain', item.id);
      e.dataTransfer.effectAllowed = 'move';
    };

    const handleKeyDown = (e: React.KeyboardEvent) => {
      if (e.target !== e.currentTarget) return;

      if (e.key === ' ') {
        e.preventDefault();
        useFluxaStore.getState().selectDownload(item.id, true, false);
        return;
      }
      if (e.key === 'Enter') {
        e.preventDefault();
        onOpenDrawer(item.id);
        return;
      }

      if (e.altKey && item.queue_id) {
        const state = useFluxaStore.getState();
        const queueId = item.queue_id;
        const queueItems = state.downloadIds.filter((id) => state.downloads[id]?.queue_id === queueId);
        const curIndex = queueItems.indexOf(item.id);
        if (e.key === 'ArrowUp' && curIndex > 0) {
          e.preventDefault();
          const next = [...queueItems];
          [next[curIndex - 1], next[curIndex]] = [next[curIndex], next[curIndex - 1]];
          state.reorderQueue(queueId, next);
        } else if (e.key === 'ArrowDown' && curIndex >= 0 && curIndex < queueItems.length - 1) {
          e.preventDefault();
          const next = [...queueItems];
          [next[curIndex + 1], next[curIndex]] = [next[curIndex], next[curIndex + 1]];
          state.reorderQueue(queueId, next);
        } else if (e.key === 'Home' && curIndex > 0) {
          e.preventDefault();
          const next = [item.id, ...queueItems.filter((id) => id !== item.id)];
          state.reorderQueue(queueId, next);
        } else if (e.key === 'End' && curIndex >= 0 && curIndex < queueItems.length - 1) {
          e.preventDefault();
          const next = [...queueItems.filter((id) => id !== item.id), item.id];
          state.reorderQueue(queueId, next);
        }
      }
    };

    const rowStyle: React.CSSProperties | undefined =
      start !== undefined && size !== undefined
        ? {
            position: 'absolute',
            top: `${start}px`,
            left: 0,
            width: '100%',
            height: `${size}px`,
            contain: 'strict',
          }
        : undefined;

    return (
      <>
        <div
          role="row"
          aria-selected={selected}
          data-testid={`download-row-${item.id}`}
          onClick={onSelect}
          onDoubleClick={handleDoubleClick}
          onContextMenu={handleContextMenu}
          draggable={true}
          onDragStart={handleDragStart}
          onKeyDown={handleKeyDown}
          tabIndex={0}
          style={rowStyle}
          className={`group relative flex items-center border-b border-border/60 cursor-pointer select-none outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-accent-primary ${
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
          <div role="gridcell" className="flex items-center gap-3 w-1/3 min-w-[180px] max-w-sm truncate pr-2">
            <div className="p-1 rounded-control bg-surface border border-border shrink-0">
              {getFileIcon(item.category_id, compact)}
            </div>

            <div className="flex flex-col flex-1 min-w-0 truncate leading-tight">
              <span
                className="font-medium text-content-primary truncate hover:text-accent-primary"
                title={item.file_name}
              >
                {item.file_name}
              </span>
              {!compact && (
                <div className="flex items-center gap-2 text-[11px] text-content-muted mt-0.5 min-w-0 w-full">
                  <span className="truncate shrink-0 max-w-[120px]">{getHostName(item.url)}</span>
                  {item.error && (
                    <span
                      data-testid="download-error-label"
                      className="text-status-error flex items-center gap-0.5 min-w-0 flex-1 truncate"
                      title={item.error}
                    >
                      <AlertCircle className="w-3 h-3 shrink-0" />
                      <span className="truncate">{formatErrorMessage(item.error)}</span>
                    </span>
                  )}
                </div>
              )}
            </div>
          </div>

          {/* Progress & Segment Map Column */}
          <div
            role="gridcell"
            data-testid="download-progress-segments"
            className="flex-1 min-w-[160px] max-w-md flex flex-col justify-center px-4"
          >
            <div className="flex items-center justify-between gap-2 text-[11px] mb-1 leading-none">
              <span className="font-mono font-medium tabular-nums text-content-primary shrink-0 whitespace-nowrap">
                {percentLabel}
              </span>
              <span
                className="font-mono tabular-nums text-content-muted text-[10px] truncate min-w-0 whitespace-nowrap text-right"
                title={sizeLabel}
              >
                {sizeLabel}
              </span>
            </div>

            {/* Gradient Progress Bar */}
            <div
              role="progressbar"
              aria-label={`${item.file_name} download progress`}
              aria-valuemin={0}
              aria-valuemax={100}
              aria-valuenow={isIndeterminate ? undefined : percent}
              data-testid="download-progressbar"
              className="relative w-full h-2 bg-surface rounded-full overflow-hidden border border-border/40"
            >
              <div
                data-testid="download-progressbar-fill"
                className={`h-full rounded-full relative overflow-hidden ${
                  item.status === 'downloading' ? 'transition-none' : 'transition-[width] duration-150'
                } ${
                  item.status === 'completed'
                    ? 'bg-status-success'
                    : item.status === 'failed'
                    ? 'bg-status-error'
                    : item.status === 'paused' ||
                      item.status === 'retrying' ||
                      item.status === 'link_expired' ||
                      item.status === 'needs_decision'
                    ? 'bg-status-warning'
                    : 'bg-gradient-progress'
                }`}
                style={{
                  width: isIndeterminate ? '100%' : `${percent}%`,
                  minWidth: !isIndeterminate && percent > 0 ? '4px' : '0%',
                  opacity: isIndeterminate ? 0.65 : 1,
                }}
              >
                {(item.status === 'downloading' ||
                  item.status === 'retrying' ||
                  item.status === 'probing' ||
                  item.status === 'merging' ||
                  item.status === 'verifying') && (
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
            role="gridcell"
            data-testid="status-badge"
            className="flex items-center gap-2 justify-end w-40 shrink-0 pr-3 font-mono text-[11px] tabular-nums"
          >
            {item.status === 'downloading' ? (
              <div className="flex items-center gap-2">
                {SPARKLINE_ICON}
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
              item.error?.includes('missing') || item.error?.includes('not found') ? (
                <span
                  data-testid="badge-file-missing"
                  className="badge badge-error inline-flex items-center gap-1 font-semibold text-[11px] px-1.5 py-0.5 rounded bg-status-error/15 text-status-error border border-status-error/30"
                  title={item.error}
                >
                  File missing
                </span>
              ) : (
                STATUS_DONE
              )
            ) : item.status === 'paused' ? (
              STATUS_PAUSED
            ) : item.status === 'failed' ? (
              STATUS_FAILED
            ) : item.status === 'retrying' ? (
              STATUS_RETRYING
            ) : item.status === 'link_expired' ? (
              STATUS_LINK_EXPIRED
            ) : item.status === 'probing' ? (
              STATUS_PROBING
            ) : item.status === 'merging' ? (
              STATUS_MERGING
            ) : item.status === 'verifying' ? (
              STATUS_VERIFYING
            ) : item.status === 'needs_decision' ? (
              <div
                className="flex items-center gap-1"
                onClick={(e) => e.stopPropagation()}
              >
                {isFileConflict ? (
                  <>
                    <button
                      type="button"
                      onClick={() => useFluxaStore.getState().resolveConflict(item.id, 'rename')}
                      className="px-1.5 py-0.5 rounded text-[10px] font-sans font-medium bg-accent-primary/15 text-accent-primary hover:bg-accent-primary/25"
                      title="Save with a unique filename"
                    >
                      Rename
                    </button>
                    <button
                      type="button"
                      onClick={() => useFluxaStore.getState().resolveConflict(item.id, 'overwrite')}
                      className="px-1.5 py-0.5 rounded text-[10px] font-sans font-medium bg-status-warning/15 text-status-warning hover:bg-status-warning/25"
                      title="Overwrite existing file"
                    >
                      Replace
                    </button>
                    <button
                      type="button"
                      onClick={() => useFluxaStore.getState().resolveConflict(item.id, 'skip')}
                      className="px-1.5 py-0.5 rounded text-[10px] font-sans font-medium bg-surface border border-border text-content-muted hover:text-content-primary"
                      title="Skip download"
                    >
                      Skip
                    </button>
                  </>
                ) : (
                  <>
                    <button
                      type="button"
                      onClick={() => useFluxaStore.getState().resolveRemoteChanged(item.id, true)}
                      className="px-1.5 py-0.5 rounded text-[10px] font-sans font-medium bg-status-warning/15 text-status-warning hover:bg-status-warning/25"
                      title="Restart download from scratch because the remote file changed"
                    >
                      Restart
                    </button>
                    <button
                      type="button"
                      onClick={() => useFluxaStore.getState().resolveRemoteChanged(item.id, false)}
                      className="px-1.5 py-0.5 rounded text-[10px] font-sans font-medium bg-surface border border-border text-content-muted hover:text-content-primary"
                      title="Keep current partial file and pause"
                    >
                      Keep
                    </button>
                  </>
                )}
                <span className="sr-only">{STATUS_NEEDS_DECISION}</span>
              </div>
            ) : (
              STATUS_QUEUED
            )}
          </div>

          {/* Hover & Focus Actions (keyboard-accessible via focus-within) */}
          <div
            role="gridcell"
            className="flex items-center justify-end gap-1 w-24 shrink-0 opacity-0 group-hover:opacity-100 group-focus-within:opacity-100 focus-within:opacity-100 transition-opacity"
          >
            {item.status === 'downloading' || item.status === 'retrying' ? (
              <button
                type="button"
                data-testid="pause-button"
                aria-label={`Pause ${item.file_name}`}
                onClick={(e) => {
                  e.stopPropagation();
                  e.preventDefault();
                  onPause(item.id);
                }}
                className="glass-btn-sm h-7 w-7 p-0 rounded-control text-content-secondary hover:text-status-warning hover:bg-status-warning/10"
                title="Pause"
              >
                {ICON_PAUSE}
              </button>
            ) : item.status === 'completed' ? (
              <button
                type="button"
                data-testid="folder-button"
                aria-label={`Open containing folder for ${item.file_name}`}
                onClick={handleOpenFolder}
                className="glass-btn-sm h-7 w-7 p-0 rounded-control text-content-secondary hover:text-accent-primary hover:bg-surface-hover"
                title="Open Folder"
              >
                {ICON_FOLDER}
              </button>
            ) : item.status === 'link_expired' ? (
              <button
                type="button"
                data-testid="refresh-link-button"
                aria-label={`Refresh expired link for ${item.file_name}`}
                onClick={(e) => {
                  e.stopPropagation();
                  e.preventDefault();
                  useFluxaStore.getState().openRefreshLinkDialog(item.id, item.file_name, item.url);
                }}
                className="glass-btn-sm h-7 w-7 p-0 rounded-control text-status-warning hover:bg-status-warning/15"
                title="Refresh Expired Link"
              >
                {ICON_REFRESH}
              </button>
            ) : (
              <button
                type="button"
                data-testid="resume-button"
                aria-label={`${item.status === 'failed' ? 'Retry' : 'Resume'} ${item.file_name}`}
                onClick={(e) => {
                  e.stopPropagation();
                  e.preventDefault();
                  item.status === 'failed' ? onRetry(item.id) : onResume(item.id);
                }}
                className="glass-btn-sm h-7 w-7 p-0 rounded-control text-content-secondary hover:text-status-success hover:bg-status-success/10"
                title="Resume / Retry"
              >
                {ICON_PLAY}
              </button>
            )}

            <button
              type="button"
              data-testid="details-button"
              aria-label={`Details for ${item.file_name}`}
              onClick={(e) => {
                e.stopPropagation();
                e.preventDefault();
                onOpenDrawer(item.id);
              }}
              className="glass-btn-sm h-7 w-7 p-0 rounded-control text-content-secondary hover:text-content-primary hover:bg-surface-hover"
              title="Details & Properties"
            >
              {ICON_INFO}
            </button>

            <button
              type="button"
              data-testid="delete-button"
              aria-label={`Delete ${item.file_name} from list`}
              onClick={(e) => {
                e.stopPropagation();
                e.preventDefault();
                onDelete(item.id, false);
              }}
              className="glass-btn-sm h-7 w-7 p-0 rounded-control text-content-secondary hover:text-status-error hover:bg-status-error/10"
              title="Delete from list"
            >
              {ICON_TRASH}
            </button>
          </div>
        </div>

        {/* Portaled Context Menu */}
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
