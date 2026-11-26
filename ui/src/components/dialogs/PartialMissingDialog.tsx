import React from 'react';
import { AlertTriangle, X } from 'lucide-react';
import { useFluxaStore } from '../../store/useFluxaStore';

export const PartialMissingDialog: React.FC = () => {
  const dialog = useFluxaStore((s) => s.partialMissingDialog);
  const closeDialog = useFluxaStore((s) => s.closePartialMissingDialog);
  const restartDownload = useFluxaStore((s) => s.restartDownload);
  const [restarting, setRestarting] = React.useState(false);

  React.useEffect(() => {
    if (!dialog.isOpen) return;
    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        closeDialog();
      }
    };
    window.addEventListener('keydown', handleKeyDown, true);
    return () => window.removeEventListener('keydown', handleKeyDown, true);
  }, [dialog.isOpen, closeDialog]);

  if (!dialog.isOpen || !dialog.downloadId) return null;

  const handleRestart = async () => {
    setRestarting(true);
    try {
      await restartDownload(dialog.downloadId!);
      closeDialog();
    } finally {
      setRestarting(false);
    }
  };

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-labelledby="partial-missing-title"
      className="fixed inset-0 z-50 flex items-center justify-center p-4 bg-black/60 backdrop-blur-sm animate-in fade-in duration-150"
      onKeyDown={(e) => {
        if (e.key === 'Escape') closeDialog();
      }}
    >
      <div className="w-full max-w-md glass-panel rounded-window shadow-glass border border-border p-5 text-xs text-content-primary">
        <div className="flex items-center justify-between pb-3 border-b border-border mb-3">
          <div className="flex items-center gap-2 text-status-warning">
            <AlertTriangle className="w-4 h-4" />
            <h2 id="partial-missing-title" className="text-sm font-semibold text-content-primary">
              Partial File Missing
            </h2>
          </div>
          <button
            onClick={closeDialog}
            className="text-content-muted hover:text-content-primary p-1 rounded-control hover:bg-surface-hover"
            aria-label="Close"
          >
            <X className="w-4 h-4" />
          </button>
        </div>

        <p className="text-content-secondary leading-relaxed mb-4">
          Partial file was deleted from disk. Do you want to download{' '}
          <strong className="text-content-primary">{dialog.fileName}</strong> again from the beginning?
        </p>

        <div className="flex justify-end gap-2 pt-2 border-t border-border">
          <button
            type="button"
            onClick={closeDialog}
            className="px-3 py-1.5 rounded-control glass-btn hover:bg-surface-hover font-medium"
          >
            Cancel
          </button>
          <button
            type="button"
            disabled={restarting}
            onClick={handleRestart}
            className="px-3 py-1.5 rounded-control bg-accent-primary text-white font-semibold hover:bg-accent-primary/90 transition-colors"
          >
            {restarting ? 'Restarting...' : 'Download from Beginning'}
          </button>
        </div>
      </div>
    </div>
  );
};
