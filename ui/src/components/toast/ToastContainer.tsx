import React from 'react';
import { CheckCircle2, AlertCircle, FolderOpen, FileText, X } from 'lucide-react';
import { useFluxaStore, ToastItem } from '../../store/useFluxaStore';
import { formatBytes } from '../../lib/formatters';
import { coreClient } from '../../lib/coreClient';

export const ToastContainer: React.FC = () => {
  const toasts = useFluxaStore((s) => s.toasts);
  const dismissToast = useFluxaStore((s) => s.dismissToast);

  if (toasts.length === 0) return null;

  return (
    <div className="fixed bottom-10 right-4 z-50 flex flex-col gap-2.5 max-w-sm w-full pointer-events-none">
      {toasts.map((toast) => (
        <ToastCard key={toast.id} toast={toast} onDismiss={() => dismissToast(toast.id)} />
      ))}
    </div>
  );
};

const ToastCard: React.FC<{ toast: ToastItem; onDismiss: () => void }> = ({
  toast,
  onDismiss,
}) => {
  const remainingRef = React.useRef(5000);
  const timerRef = React.useRef<ReturnType<typeof setTimeout> | null>(null);
  const startTimeRef = React.useRef<number>(Date.now());

  const startTimer = React.useCallback(() => {
    startTimeRef.current = Date.now();
    timerRef.current = setTimeout(() => {
      onDismiss();
    }, remainingRef.current);
  }, [onDismiss]);

  const pauseTimer = React.useCallback(() => {
    if (timerRef.current) {
      clearTimeout(timerRef.current);
      timerRef.current = null;
    }
    const elapsed = Date.now() - startTimeRef.current;
    remainingRef.current = Math.max(500, remainingRef.current - elapsed);
  }, []);

  React.useEffect(() => {
    startTimer();
    return () => {
      if (timerRef.current) clearTimeout(timerRef.current);
    };
  }, [startTimer]);

  const handleOpenFile = async () => {
    const fullPath = `${toast.dir}\\${toast.fileName}`;
    await coreClient.openFile(fullPath);
    onDismiss();
  };

  const handleOpenFolder = async () => {
    const fullPath = toast.dir
      ? toast.dir.endsWith('\\') || toast.dir.endsWith('/')
        ? `${toast.dir}${toast.fileName}`
        : `${toast.dir}\\${toast.fileName}`
      : toast.fileName || '';
    await coreClient.revealInFolder(fullPath);
    onDismiss();
  };

  if (toast.type === 'error') {
    return (
      <div
        data-testid="toast-card-error"
        onMouseEnter={pauseTimer}
        onMouseLeave={startTimer}
        className="pointer-events-auto glass-panel shadow-glass border border-status-error/40 bg-surface/90 rounded-card p-3 flex flex-col gap-2 select-none animate-in fade-in slide-in-from-right-4 duration-200"
      >
        <div className="flex items-start justify-between gap-2">
          <div className="flex items-start gap-2">
            <div className="p-1 rounded-full bg-status-error/15 text-status-error shrink-0 mt-0.5">
              <AlertCircle className="w-4 h-4" />
            </div>
            <div className="flex flex-col leading-tight">
              <span className="text-[11px] font-semibold text-status-error uppercase tracking-wider">
                {toast.title || 'Error'}
              </span>
              <span className="text-xs text-content-primary mt-0.5 break-all">
                {toast.message}
              </span>
            </div>
          </div>
          <button
            onClick={onDismiss}
            className="text-content-muted hover:text-content-primary p-0.5 rounded-control transition-colors"
          >
            <X className="w-3.5 h-3.5" />
          </button>
        </div>
      </div>
    );
  }

  return (
    <div
      onMouseEnter={pauseTimer}
      onMouseLeave={startTimer}
      className="pointer-events-auto glass-panel shadow-glass border border-status-success/30 rounded-card p-3 flex flex-col gap-2 select-none animate-in fade-in slide-in-from-right-4 duration-200"
    >
      <div className="flex items-start justify-between gap-2">
        <div className="flex items-center gap-2 truncate">
          <div className="p-1 rounded-full bg-status-success/15 text-status-success shrink-0">
            <CheckCircle2 className="w-4 h-4" />
          </div>
          <div className="flex flex-col truncate leading-tight">
            <span className="text-[11px] font-semibold text-status-success uppercase tracking-wider">
              Download Complete
            </span>
            <span className="text-xs font-medium text-content-primary truncate" title={toast.fileName}>
              {toast.fileName}
            </span>
          </div>
        </div>

        <button
          onClick={onDismiss}
          className="text-content-muted hover:text-content-primary p-0.5 rounded-control transition-colors"
        >
          <X className="w-3.5 h-3.5" />
        </button>
      </div>

      <div className="text-[11px] text-content-muted">
        Size: <span className="font-mono text-content-secondary">{formatBytes(toast.size)}</span>
      </div>

      <div className="flex items-center gap-2 pt-1 border-t border-border/50">
        <button
          onClick={handleOpenFile}
          className="glass-btn h-7 px-2.5 text-xs flex-1 text-content-primary hover:text-accent-primary"
        >
          <FileText className="w-3 h-3 mr-1" />
          <span>Open</span>
        </button>
        <button
          onClick={handleOpenFolder}
          className="glass-btn h-7 px-2.5 text-xs flex-1 text-content-secondary hover:text-content-primary"
        >
          <FolderOpen className="w-3 h-3 mr-1" />
          <span>Folder</span>
        </button>
      </div>
    </div>
  );
};
