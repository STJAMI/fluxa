import React from 'react';
import { HardDrive, FolderOpen, ShieldCheck } from 'lucide-react';
import { useFluxaStore } from '../../store/useFluxaStore';
import { coreClient } from '../../lib/coreClient';

export const StatusBar: React.FC = () => {
  const { downloads, selectedIds, settings, activeCount } = useFluxaStore();
  const totalCount = Object.keys(downloads).length;

  const handleOpenDefaultDir = async () => {
    if (settings.default_download_dir) {
      await coreClient.revealInFolder(settings.default_download_dir);
    }
  };

  return (
    <footer className="h-7 border-t border-border bg-surface/90 backdrop-blur-glass flex items-center justify-between px-3 text-[11px] text-content-muted select-none shrink-0 z-10">
      {/* Left: Counts and Selection status */}
      <div className="flex items-center gap-3">
        <div className="flex items-center gap-1.5">
          <span className={`w-1.5 h-1.5 rounded-full ${activeCount > 0 ? 'bg-status-success animate-pulse' : 'bg-content-muted'}`} />
          <span className="text-content-secondary font-medium">
            {activeCount} active
          </span>
          <span className="text-content-muted">/ {totalCount} total</span>
        </div>

        {selectedIds.length > 0 && (
          <>
            <span className="text-border">|</span>
            <span className="text-accent-primary font-medium">
              {selectedIds.length} selected
            </span>
          </>
        )}
      </div>

      {/* Right: Path reveal & Antivirus status */}
      <div className="flex items-center gap-3">
        {settings.antivirus_enabled && (
          <div className="flex items-center gap-1 text-content-muted" title="Defender antivirus scanning enabled">
            <ShieldCheck className="w-3.5 h-3.5 text-status-success" />
            <span className="hidden sm:inline">Protected</span>
          </div>
        )}

        <button
          onClick={handleOpenDefaultDir}
          className="flex items-center gap-1 text-content-muted hover:text-content-primary transition-colors truncate max-w-xs"
          title={`Default download directory: ${settings.default_download_dir || 'Downloads'}`}
        >
          <FolderOpen className="w-3.5 h-3.5 shrink-0" />
          <span className="truncate">{settings.default_download_dir || 'Downloads'}</span>
        </button>

        <div className="flex items-center gap-1 text-content-muted">
          <HardDrive className="w-3.5 h-3.5" />
          <span>Offline</span>
        </div>
      </div>
    </footer>
  );
};
