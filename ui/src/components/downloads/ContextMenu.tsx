import React, { useEffect, useRef } from 'react';
import {
  FileText,
  FolderOpen,
  Play,
  Pause,
  RotateCcw,
  Copy,
  Info,
  Trash2,
  Check,
} from 'lucide-react';
import { DownloadItem } from '../../lib/types.gen';
import { coreClient } from '../../lib/coreClient';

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
  const [copied, setCopied] = React.useState(false);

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
      document.removeEventListener('mousedown', handleClickOutside);
      document.removeEventListener('keydown', handleKeyDown, true);
    };
  }, [onClose]);

  // Adjust menu position so it doesn't overflow the viewport
  const adjustedX = Math.min(x, window.innerWidth - 220);
  const adjustedY = Math.min(y, window.innerHeight - 300);

  const handleCopyUrl = async () => {
    await navigator.clipboard.writeText(item.url);
    setCopied(true);
    setTimeout(() => onClose(), 400);
  };

  const handleOpenFile = async () => {
    const fullPath = `${item.dir}\\${item.file_name}`;
    await coreClient.openFile(fullPath);
    onClose();
  };

  const handleOpenFolder = async () => {
    await coreClient.revealInFolder(item.dir);
    onClose();
  };

  return (
    <div
      ref={menuRef}
      data-testid="context-menu"
      style={{ left: `${adjustedX}px`, top: `${adjustedY}px` }}
      className="fixed z-50 w-52 glass-panel shadow-glass rounded-control py-1 text-xs select-none border border-border animate-in fade-in zoom-in-95 duration-100"
    >
      {item.status === 'completed' && (
        <button
          onClick={handleOpenFile}
          className="w-full flex items-center gap-2.5 px-3 py-1.5 text-content-primary hover:bg-surface-hover hover:text-accent-primary transition-colors text-left"
        >
          <FileText className="w-3.5 h-3.5" />
          <span>Open File</span>
        </button>
      )}

      <button
        onClick={handleOpenFolder}
        className="w-full flex items-center gap-2.5 px-3 py-1.5 text-content-primary hover:bg-surface-hover hover:text-accent-primary transition-colors text-left"
      >
        <FolderOpen className="w-3.5 h-3.5" />
        <span>Open Containing Folder</span>
      </button>

      <div className="h-px bg-border my-1" />

      {item.status === 'downloading' || item.status === 'retrying' ? (
        <button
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
          onClick={() => {
            onResume(item.id);
            onClose();
          }}
          className="w-full flex items-center gap-2.5 px-3 py-1.5 text-content-primary hover:bg-surface-hover hover:text-status-success transition-colors text-left"
        >
          <Play className="w-3.5 h-3.5" />
          <span>Resume Download</span>
        </button>
      ) : (
        <button
          onClick={() => {
            onRetry(item.id);
            onClose();
          }}
          className="w-full flex items-center gap-2.5 px-3 py-1.5 text-content-primary hover:bg-surface-hover hover:text-accent-primary transition-colors text-left"
        >
          <RotateCcw className="w-3.5 h-3.5" />
          <span>Redownload / Retry</span>
        </button>
      )}

      <button
        onClick={handleCopyUrl}
        className="w-full flex items-center gap-2.5 px-3 py-1.5 text-content-primary hover:bg-surface-hover hover:text-accent-primary transition-colors text-left"
      >
        {copied ? <Check className="w-3.5 h-3.5 text-status-success" /> : <Copy className="w-3.5 h-3.5" />}
        <span>{copied ? 'Copied URL!' : 'Copy Download Link'}</span>
      </button>

      <div className="h-px bg-border my-1" />

      <button
        onClick={() => {
          onOpenDrawer(item.id);
          onClose();
        }}
        className="w-full flex items-center gap-2.5 px-3 py-1.5 text-content-primary hover:bg-surface-hover hover:text-accent-primary transition-colors text-left"
      >
        <Info className="w-3.5 h-3.5" />
        <span>Properties / Details</span>
      </button>

      <div className="h-px bg-border my-1" />

      <button
        onClick={() => {
          onDelete(item.id, false);
          onClose();
        }}
        className="w-full flex items-center gap-2.5 px-3 py-1.5 text-content-primary hover:bg-surface-hover hover:text-status-error transition-colors text-left"
      >
        <Trash2 className="w-3.5 h-3.5" />
        <span>Delete from List</span>
      </button>

      <button
        onClick={() => {
          onDelete(item.id, true);
          onClose();
        }}
        className="w-full flex items-center gap-2.5 px-3 py-1.5 text-status-error hover:bg-status-error/15 transition-colors text-left"
      >
        <Trash2 className="w-3.5 h-3.5" />
        <span>Delete File from Disk</span>
      </button>
    </div>
  );
};
