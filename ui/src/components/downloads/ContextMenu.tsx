import React, { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import {
  FileText,
  FolderOpen,
  Play,
  Pause,
  RotateCcw,
  RefreshCw,
  Copy,
  Info,
  Trash2,
  Check,
  ListOrdered,
  ArrowUp,
  ArrowDown,
  ChevronsUp,
  ChevronsDown,
} from 'lucide-react';
import { DownloadItem } from '../../lib/types.gen';
import { coreClient } from '../../lib/coreClient';
import { joinDownloadPath } from '../../lib/formatters';
import { useFluxaStore } from '../../store/useFluxaStore';

interface ContextMenuProps {
  x: number;
  y: number;
  item: DownloadItem;
  onClose: () => void;
  onOpenDrawer: (id: string) => void;
  onPause: (id: string) => void;
  onResume: (id: string) => void;
  onRetry: (id: string) => void;
  onDelete: (id: string, deleteDisk: boolean) => void;
}

export const ContextMenu: React.FC<ContextMenuProps> = ({
  x,
  y,
  item,
  onClose,
  onOpenDrawer,
  onPause,
  onResume,
  onRetry,
  onDelete,
}) => {
  const menuRef = useRef<HTMLDivElement>(null);
  const submenuCloseTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const copyCloseTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const [copied, setCopied] = useState(false);
  const [showQueueSubmenu, setShowQueueSubmenu] = useState(false);
  const [position, setPosition] = useState<{ left: number; top: number; flipSubmenuLeft: boolean }>(
    () => ({
      left: Math.max(8, Math.min(x, (typeof window !== 'undefined' ? window.innerWidth : 1280) - 224)),
      top: Math.max(8, Math.min(y, (typeof window !== 'undefined' ? window.innerHeight : 800) - 320)),
      flipSubmenuLeft: false,
    })
  );

  const clearCloseTimer = () => {
    if (submenuCloseTimerRef.current) {
      clearTimeout(submenuCloseTimerRef.current);
      submenuCloseTimerRef.current = null;
    }
  };

  const scheduleCloseSubmenu = () => {
    clearCloseTimer();
    submenuCloseTimerRef.current = setTimeout(() => {
      setShowQueueSubmenu(false);
    }, 180);
  };

  const openSubmenu = () => {
    clearCloseTimer();
    setShowQueueSubmenu(true);
  };

  const queues = useFluxaStore((s) => s.queues);
  const activeFilter = useFluxaStore((s) => s.activeFilter);
  const moveDownloadToQueue = useFluxaStore((s) => s.moveDownloadToQueue);
  const reorderQueue = useFluxaStore((s) => s.reorderQueue);
  const openConfirmDialog = useFluxaStore((s) => s.openConfirmDialog);
  const openRefreshLinkDialog = useFluxaStore((s) => s.openRefreshLinkDialog);
  const showErrorToast = useFluxaStore((s) => s.showErrorToast);
  const downloads = useFluxaStore((s) => s.downloads);
  const downloadIds = useFluxaStore((s) => s.downloadIds);
  const selectedIds = useFluxaStore((s) => s.selectedIds);

  const targetIds =
    selectedIds.includes(item.id) && selectedIds.length > 1
      ? selectedIds
      : [item.id];
  const targetCount = targetIds.length;

  // Eligible IDs per status for mixed multi-select actions
  const pausableIds = targetIds.filter((id) => {
    const st = downloads[id]?.status;
    return st === 'downloading' || st === 'retrying' || st === 'probing';
  });
  const resumableIds = targetIds.filter((id) => {
    const st = downloads[id]?.status;
    return st === 'paused' || st === 'queued';
  });
  const retryableIds = targetIds.filter((id) => {
    const st = downloads[id]?.status;
    return st === 'failed' || st === 'completed' || st === 'needs_decision';
  });

  const isQueueView = activeFilter.type === 'queue';
  const queueId = isQueueView ? activeFilter.queueId : item.queue_id;
  const queueItems = queueId
    ? downloadIds.filter((id) => downloads[id]?.queue_id === queueId)
    : [];
  const curIndex = queueItems.indexOf(item.id);

  // Measure actual menu dimensions after mount and clamp strictly within viewport
  useLayoutEffect(() => {
    const el = menuRef.current;
    if (!el || typeof window === 'undefined') return;
    const rect = el.getBoundingClientRect();
    const pad = 8;
    const menuW = rect.width || 216;
    const menuH = rect.height || 300;
    const clampedLeft = Math.max(pad, Math.min(x, window.innerWidth - menuW - pad));
    const clampedTop = Math.max(pad, Math.min(y, window.innerHeight - menuH - pad));
    const flipSubmenuLeft = clampedLeft + menuW + 200 > window.innerWidth;
    setPosition({ left: clampedLeft, top: clampedTop, flipSubmenuLeft });
  }, [x, y, isQueueView, targetCount]);

  useEffect(() => {
    const handleClickOutside = (e: MouseEvent) => {
      if (menuRef.current && !menuRef.current.contains(e.target as Node)) {
        onClose();
      }
    };
    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        onClose();
      }
    };

    document.addEventListener('mousedown', handleClickOutside);
    document.addEventListener('keydown', handleKeyDown, true);
    return () => {
      clearCloseTimer();
      if (copyCloseTimerRef.current) {
        clearTimeout(copyCloseTimerRef.current);
        copyCloseTimerRef.current = null;
      }
      document.removeEventListener('mousedown', handleClickOutside);
      document.removeEventListener('keydown', handleKeyDown, true);
    };
  }, [onClose]);

  const handleMoveToTop = () => {
    if (!queueId || curIndex <= 0) return;
    const newItems = [item.id, ...queueItems.filter((id) => id !== item.id)];
    reorderQueue(queueId, newItems);
    onClose();
  };

  const handleMoveUp = () => {
    if (!queueId || curIndex <= 0) return;
    const newItems = [...queueItems];
    [newItems[curIndex - 1], newItems[curIndex]] = [newItems[curIndex], newItems[curIndex - 1]];
    reorderQueue(queueId, newItems);
    onClose();
  };

  const handleMoveDown = () => {
    if (!queueId || curIndex < 0 || curIndex >= queueItems.length - 1) return;
    const newItems = [...queueItems];
    [newItems[curIndex + 1], newItems[curIndex]] = [newItems[curIndex], newItems[curIndex + 1]];
    reorderQueue(queueId, newItems);
    onClose();
  };

  const handleMoveToBottom = () => {
    if (!queueId || curIndex < 0 || curIndex >= queueItems.length - 1) return;
    const newItems = [...queueItems.filter((id) => id !== item.id), item.id];
    reorderQueue(queueId, newItems);
    onClose();
  };

  const handleCopyUrl = async () => {
    try {
      await navigator.clipboard.writeText(item.url);
      setCopied(true);
      copyCloseTimerRef.current = setTimeout(() => onClose(), 400);
    } catch {
      showErrorToast('Clipboard access was denied.', 'Copy Failed');
      onClose();
    }
  };

  const handleOpenFile = async () => {
    const fullPath = joinDownloadPath(item.dir, item.file_name);
    await coreClient.openFile(fullPath, item.id);
    onClose();
  };

  const handleOpenFolder = async () => {
    const fullPath = joinDownloadPath(item.dir, item.file_name);
    await coreClient.revealInFolder(fullPath, item.id);
    onClose();
  };

  const handleDeleteFromDisk = () => {
    const ids = [...targetIds];
    const count = ids.length;
    onClose();
    openConfirmDialog({
      title: count > 1 ? `Delete ${count} files from disk?` : 'Delete file from disk?',
      message:
        count > 1
          ? `Permanently delete ${count} selected files from your computer? This action cannot be undone.`
          : `Permanently delete "${item.file_name}" from your computer? This action cannot be undone.`,
      confirmLabel: count > 1 ? `Delete ${count} files` : 'Delete File',
      danger: true,
      onConfirm: async () => {
        for (const id of ids) {
          await onDelete(id, true);
        }
      },
    });
  };

  const menuContent = (
    <div
      ref={menuRef}
      data-testid="context-menu"
      aria-label="Download actions"
      style={{ left: `${position.left}px`, top: `${position.top}px` }}
      className="fixed z-50 w-56 glass-panel shadow-glass rounded-control py-1 text-xs select-none border border-border animate-in fade-in zoom-in-95 duration-100"
    >
      {item.status === 'completed' && targetCount === 1 && (
        <button
          type="button"
          onClick={handleOpenFile}
          className="w-full flex items-center gap-2.5 px-3 py-1.5 text-content-primary hover:bg-surface-hover hover:text-accent-primary transition-colors text-left"
        >
          <FileText className="w-3.5 h-3.5" />
          <span>Open File</span>
        </button>
      )}

      {targetCount === 1 && (
        <button
          type="button"
          onClick={handleOpenFolder}
          className="w-full flex items-center gap-2.5 px-3 py-1.5 text-content-primary hover:bg-surface-hover hover:text-accent-primary transition-colors text-left"
        >
          <FolderOpen className="w-3.5 h-3.5" />
          <span>Open Containing Folder</span>
        </button>
      )}

      {targetCount === 1 && <div className="h-px bg-border my-1" />}

      {targetCount === 1 ? (
        item.status === 'downloading' || item.status === 'retrying' || item.status === 'probing' ? (
          <button
            type="button"
            onClick={() => {
              onPause(item.id);
              onClose();
            }}
            className="w-full flex items-center gap-2.5 px-3 py-1.5 text-content-primary hover:bg-surface-hover hover:text-status-warning transition-colors text-left"
          >
            <Pause className="w-3.5 h-3.5" />
            <span>Pause Download</span>
          </button>
        ) : item.status === 'paused' || item.status === 'queued' ? (
          <button
            type="button"
            onClick={() => {
              onResume(item.id);
              onClose();
            }}
            className="w-full flex items-center gap-2.5 px-3 py-1.5 text-content-primary hover:bg-surface-hover hover:text-status-success transition-colors text-left"
          >
            <Play className="w-3.5 h-3.5" />
            <span>Resume Download</span>
          </button>
        ) : item.status === 'link_expired' ? (
          <button
            type="button"
            onClick={() => {
              openRefreshLinkDialog(item.id, item.file_name, item.url);
              onClose();
            }}
            className="w-full flex items-center gap-2.5 px-3 py-1.5 text-status-warning hover:bg-surface-hover transition-colors text-left"
          >
            <RefreshCw className="w-3.5 h-3.5" />
            <span>Refresh Expired Link</span>
          </button>
        ) : (
          <button
            type="button"
            onClick={() => {
              onRetry(item.id);
              onClose();
            }}
            className="w-full flex items-center gap-2.5 px-3 py-1.5 text-content-primary hover:bg-surface-hover hover:text-accent-primary transition-colors text-left"
          >
            <RotateCcw className="w-3.5 h-3.5" />
            <span>Redownload / Retry</span>
          </button>
        )
      ) : (
        <>
          {pausableIds.length > 0 && (
            <button
              type="button"
              onClick={() => {
                pausableIds.forEach((id) => onPause(id));
                onClose();
              }}
              className="w-full flex items-center gap-2.5 px-3 py-1.5 text-content-primary hover:bg-surface-hover hover:text-status-warning transition-colors text-left"
            >
              <Pause className="w-3.5 h-3.5" />
              <span>Pause {pausableIds.length} active</span>
            </button>
          )}
          {resumableIds.length > 0 && (
            <button
              type="button"
              onClick={() => {
                resumableIds.forEach((id) => onResume(id));
                onClose();
              }}
              className="w-full flex items-center gap-2.5 px-3 py-1.5 text-content-primary hover:bg-surface-hover hover:text-status-success transition-colors text-left"
            >
              <Play className="w-3.5 h-3.5" />
              <span>Resume {resumableIds.length} paused/queued</span>
            </button>
          )}
          {retryableIds.length > 0 && (
            <button
              type="button"
              onClick={() => {
                retryableIds.forEach((id) => onRetry(id));
                onClose();
              }}
              className="w-full flex items-center gap-2.5 px-3 py-1.5 text-content-primary hover:bg-surface-hover hover:text-accent-primary transition-colors text-left"
            >
              <RotateCcw className="w-3.5 h-3.5" />
              <span>Retry {retryableIds.length} item{retryableIds.length > 1 ? 's' : ''}</span>
            </button>
          )}
        </>
      )}

      {targetCount === 1 && (
        <button
          type="button"
          onClick={handleCopyUrl}
          className="w-full flex items-center gap-2.5 px-3 py-1.5 text-content-primary hover:bg-surface-hover hover:text-accent-primary transition-colors text-left"
        >
          {copied ? <Check className="w-3.5 h-3.5 text-status-success" /> : <Copy className="w-3.5 h-3.5" />}
          <span>{copied ? 'Copied URL!' : 'Copy Download Link'}</span>
        </button>
      )}

      <div className="h-px bg-border my-1" />

      {targetCount === 1 && (
        <button
          type="button"
          onClick={() => {
            onOpenDrawer(item.id);
            onClose();
          }}
          className="w-full flex items-center gap-2.5 px-3 py-1.5 text-content-primary hover:bg-surface-hover hover:text-accent-primary transition-colors text-left"
        >
          <Info className="w-3.5 h-3.5" />
          <span>Properties / Details</span>
        </button>
      )}

      {/* Queue Move & Reordering */}
      {targetCount === 1 && <div className="h-px bg-border my-1" />}

      {isQueueView && targetCount === 1 && queueItems.length > 1 && (
        <>
          <button
            type="button"
            disabled={curIndex <= 0}
            onClick={handleMoveToTop}
            className="w-full flex items-center justify-between px-3 py-1.5 text-content-primary hover:bg-surface-hover hover:text-accent-primary transition-colors text-left disabled:opacity-40 disabled:pointer-events-none"
          >
            <div className="flex items-center gap-2.5">
              <ChevronsUp className="w-3.5 h-3.5" />
              <span>Move to Top</span>
            </div>
            <kbd className="font-mono text-[9px] text-content-muted">Alt+Home</kbd>
          </button>
          <button
            type="button"
            disabled={curIndex <= 0}
            onClick={handleMoveUp}
            className="w-full flex items-center justify-between px-3 py-1.5 text-content-primary hover:bg-surface-hover hover:text-accent-primary transition-colors text-left disabled:opacity-40 disabled:pointer-events-none"
          >
            <div className="flex items-center gap-2.5">
              <ArrowUp className="w-3.5 h-3.5" />
              <span>Move Up</span>
            </div>
            <kbd className="font-mono text-[9px] text-content-muted">Alt+Up</kbd>
          </button>
          <button
            type="button"
            disabled={curIndex < 0 || curIndex >= queueItems.length - 1}
            onClick={handleMoveDown}
            className="w-full flex items-center justify-between px-3 py-1.5 text-content-primary hover:bg-surface-hover hover:text-accent-primary transition-colors text-left disabled:opacity-40 disabled:pointer-events-none"
          >
            <div className="flex items-center gap-2.5">
              <ArrowDown className="w-3.5 h-3.5" />
              <span>Move Down</span>
            </div>
            <kbd className="font-mono text-[9px] text-content-muted">Alt+Down</kbd>
          </button>
          <button
            type="button"
            disabled={curIndex < 0 || curIndex >= queueItems.length - 1}
            onClick={handleMoveToBottom}
            className="w-full flex items-center justify-between px-3 py-1.5 text-content-primary hover:bg-surface-hover hover:text-accent-primary transition-colors text-left disabled:opacity-40 disabled:pointer-events-none"
          >
            <div className="flex items-center gap-2.5">
              <ChevronsDown className="w-3.5 h-3.5" />
              <span>Move to Bottom</span>
            </div>
            <kbd className="font-mono text-[9px] text-content-muted">Alt+End</kbd>
          </button>
          <div className="h-px bg-border my-1" />
        </>
      )}

      {/* Move to Queue */}
      <div
        className="relative"
        onMouseEnter={openSubmenu}
        onMouseLeave={scheduleCloseSubmenu}
      >
        <button
          type="button"
          onClick={(e) => {
            e.stopPropagation();
            clearCloseTimer();
            setShowQueueSubmenu((prev) => !prev);
          }}
          className="w-full flex items-center justify-between px-3 py-1.5 text-content-primary hover:bg-surface-hover hover:text-accent-primary transition-colors text-left"
        >
          <div className="flex items-center gap-2.5">
            <ListOrdered className="w-3.5 h-3.5" />
            <span>{targetCount > 1 ? `Move ${targetCount} items to Queue` : 'Move to Queue'}</span>
          </div>
          <span className="text-content-muted text-[10px]">▶</span>
        </button>

        {showQueueSubmenu && (
          <div
            data-testid="queue-submenu"
            onMouseEnter={openSubmenu}
            onMouseLeave={scheduleCloseSubmenu}
            className={`absolute top-0 -mt-1 w-48 z-50 pointer-events-auto ${
              position.flipSubmenuLeft ? 'right-full pr-1' : 'left-full pl-1'
            }`}
          >
            {/* Seamless bridge preventing hover drop between parent and submenu */}
            <div
              className={`absolute top-0 bottom-0 w-3 pointer-events-auto ${
                position.flipSubmenuLeft ? '-right-2' : '-left-2'
              }`}
            />
            <div className="glass-panel shadow-glass rounded-control py-1 border border-border">
              {queues.map((q) => {
                const allInQ = targetIds.every((id) => downloads[id]?.queue_id === q.id);
                return (
                  <button
                    key={q.id}
                    type="button"
                    disabled={allInQ}
                    onClick={async () => {
                      await Promise.all(targetIds.map((id) => moveDownloadToQueue(id, q.id)));
                      onClose();
                    }}
                    className={`w-full flex items-center justify-between px-3 py-1.5 text-left text-xs transition-colors ${
                      allInQ
                        ? 'text-accent-primary font-semibold bg-accent-primary/10'
                        : 'text-content-primary hover:bg-surface-hover hover:text-accent-primary'
                    }`}
                  >
                    <span className="truncate">{q.name}</span>
                    {allInQ && <Check className="w-3 h-3 shrink-0" />}
                  </button>
                );
              })}
            </div>
          </div>
        )}
      </div>

      <div className="h-px bg-border my-1" />

      <button
        type="button"
        onClick={() => {
          targetIds.forEach((id) => onDelete(id, false));
          onClose();
        }}
        className="w-full flex items-center gap-2.5 px-3 py-1.5 text-content-primary hover:bg-surface-hover hover:text-status-error transition-colors text-left"
      >
        <Trash2 className="w-3.5 h-3.5" />
        <span>{targetCount > 1 ? `Delete ${targetCount} items from List` : 'Delete from List'}</span>
      </button>

      <button
        type="button"
        onClick={handleDeleteFromDisk}
        className="w-full flex items-center gap-2.5 px-3 py-1.5 text-status-error hover:bg-status-error/15 transition-colors text-left"
      >
        <Trash2 className="w-3.5 h-3.5" />
        <span>{targetCount > 1 ? `Delete ${targetCount} files from Disk` : 'Delete File from Disk'}</span>
      </button>
    </div>
  );

  if (typeof document === 'undefined') return menuContent;
  return createPortal(menuContent, document.body);
};
