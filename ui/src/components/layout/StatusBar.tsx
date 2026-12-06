import React from 'react';
import { FolderOpen, ShieldCheck, Globe } from 'lucide-react';
import { useFluxaStore } from '../../store/useFluxaStore';
import { coreClient } from '../../lib/coreClient';

const ActiveCountIndicator = React.memo(() => {
  const activeCount = useFluxaStore((s) => s.activeCount);
  const totalCount = useFluxaStore((s) => s.downloadIds.length);
  return (
    <div className="flex items-center gap-1.5 whitespace-nowrap">
      <span className={`w-1.5 h-1.5 rounded-full ${activeCount > 0 ? 'bg-status-success' : 'bg-content-muted'}`} />
      <span className="text-content-secondary font-medium">
        {activeCount} active
      </span>
      <span className="text-content-muted">/ {totalCount} total</span>
    </div>
  );
});

export const StatusBar: React.FC = React.memo(() => {
  const selectedIds = useFluxaStore((s) => s.selectedIds);
  const settings = useFluxaStore((s) => s.settings);

  const handleOpenDefaultDir = async () => {
    if (settings.default_download_dir) {
      await coreClient.revealInFolder(settings.default_download_dir);
    }
  };

  const getProxyLabel = () => {
    const kind = settings.proxy?.kind;
    if (kind === 'system') return 'System proxy';
    if (kind === 'none') return 'No proxy';
    if (kind === 'http') return 'HTTP proxy';
    if (kind === 'https') return 'HTTPS proxy';
    if (kind === 'socks5') return 'SOCKS5 proxy';
    return 'No proxy';
  };

  const hideMockBadgeForScreenshot =
    typeof window !== 'undefined' &&
    new URLSearchParams(window.location.search).get('screenshot') === '1';

  return (
    <footer className="h-7 border-t border-border bg-surface/90 backdrop-blur-glass flex items-center justify-between px-3 text-[11px] text-content-muted select-none shrink-0 z-10">
      {/* Left: Counts and Selection status */}
      <div className="flex items-center gap-3">
        {coreClient.isMock && !hideMockBadgeForScreenshot && (
          <span
            data-testid="mock-core-badge"
            className="px-1.5 py-0.5 rounded text-[10px] font-semibold bg-status-warning/15 text-status-warning border border-status-warning/30 select-none"
            title="Running against offline mock core"
          >
            Mock core
          </span>
        )}
        <ActiveCountIndicator />

        {selectedIds.length > 0 && (
          <>
            <span className="text-border">|</span>
            <span className="text-accent-primary font-medium whitespace-nowrap">
              {selectedIds.length} selected
            </span>
          </>
        )}
      </div>

      {/* Right: Path reveal, Antivirus status & Proxy */}
      <div className="flex items-center gap-3">
        {settings.antivirus_enabled && (
          <div className="flex items-center gap-1 text-content-muted whitespace-nowrap" title="Defender antivirus scanning enabled">
            <ShieldCheck className="w-3.5 h-3.5 text-status-success" />
            <span className="hidden sm:inline">Protected</span>
          </div>
        )}

        <button
          type="button"
          onClick={handleOpenDefaultDir}
          className="flex items-center gap-1 text-content-muted hover:text-content-primary transition-colors truncate max-w-xs"
          title={`Default download directory: ${settings.default_download_dir || 'Downloads'}`}
        >
          <FolderOpen className="w-3.5 h-3.5 shrink-0" />
          <span className="truncate">{settings.default_download_dir || 'Downloads'}</span>
        </button>

        <div className="flex items-center gap-1 text-content-muted whitespace-nowrap" title={`Proxy: ${getProxyLabel()}`}>
          <Globe className="w-3.5 h-3.5 shrink-0" />
          <span>{getProxyLabel()}</span>
        </div>
      </div>
    </footer>
  );
});
