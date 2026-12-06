import React from 'react';
import { CheckCircle2, AlertCircle, FolderOpen, FileText, X, Link as LinkIcon, Plus } from 'lucide-react';
import { useFluxaStore, ToastItem } from '../../store/useFluxaStore';
import { formatBytes, joinDownloadPath } from '../../lib/formatters';
import { coreClient } from '../../lib/coreClient';

export const ToastContainer: React.FC = () => {
  const toasts = useFluxaStore((s) => s.toasts);
  const dismissToast = useFluxaStore((s) => s.dismissToast);

  if (toasts.length === 0) return null;

  return (
    <div
      aria-live="polite"
      aria-atomic="false"
      className="fixed bottom-10 right-4 z-50 flex flex-col gap-2.5 max-w-sm w-full pointer-events-none"
    >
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
  const openAddDialogWithRequest = useFluxaStore((s) => s.openAddDialogWithRequest);
  const remainingRef = React.useRef(toast.type === 'clipboard' ? 8000 : 5000);
  const timerRef = React.useRef<ReturnType<typeof setTimeout> | null>(null);
  const startTimeRef = React.useRef<number>(Date.now());
  const onDismissRef = React.useRef(onDismiss);
  onDismissRef.current = onDismiss;

  const startTimer = React.useCallback(() => {
    if (timerRef.current !== null) return;
    startTimeRef.current = Date.now();
    timerRef.current = setTimeout(() => {
      timerRef.current = null;
      onDismissRef.current();
    }, remainingRef.current);
  }, []);

  const pauseTimer = React.useCallback(() => {
    if (timerRef.current === null) return;
    clearTimeout(timerRef.current);
    timerRef.current = null;
    const elapsed = Date.now() - startTimeRef.current;
    remainingRef.current = Math.max(500, remainingRef.current - elapsed);
  }, []);

  React.useEffect(() => {
    startTimer();
    return () => {
      if (timerRef.current !== null) {
        clearTimeout(timerRef.current);
        timerRef.current = null;
      }
    };
  }, [startTimer]);

  const handleOpenFile = async () => {
    const fullPath = joinDownloadPath(toast.dir || '', toast.fileName || '');
    await coreClient.openFile(fullPath, toast.downloadId);
    onDismiss();
  };

  const handleOpenFolder = async () => {
    const fullPath = joinDownloadPath(toast.dir || '', toast.fileName || '');
    await coreClient.revealInFolder(fullPath, toast.downloadId);
    onDismiss();
  };

  if (toast.type === 'clipboard' && toast.clipboardUrl) {
    return (
      <div
        role="status"
        data-testid="toast-card-clipboard"
        onMouseEnter={pauseTimer}
        onMouseLeave={startTimer}
        className="pointer-events-auto glass-panel shadow-glass border border-accent-primary/40 bg-surface/95 rounded-card p-3 flex flex-col gap-2 select-none animate-in fade-in slide-in-from-right-4 duration-200"
      >
        <div className="flex items-start justify-between gap-2">
          <div className="flex items-start gap-2 min-w-0">
            <div className="p-1 rounded-full bg-accent-primary/15 text-accent-primary shrink-0 mt-0.5">
              <LinkIcon className="w-4 h-4" />
            </div>
            <div className="flex flex-col leading-tight min-w-0">
              <span className="text-[11px] font-semibold text-accent-primary uppercase tracking-wider">
                {toast.title || 'Link Detected'}
              </span>
              <span
                className="text-xs text-content-primary mt-0.5 font-mono truncate"
                title={toast.clipboardUrl}
              >
                {toast.clipboardUrl}
              </span>
            </div>
          </div>
          <button
            type="button"
            aria-label="Dismiss notification"
            onClick={onDismiss}
            className="text-content-muted hover:text-content-primary p-0.5 rounded-control transition-colors shrink-0"
          >
            <X className="w-3.5 h-3.5" />
          </button>
        </div>
        <div className="flex items-center gap-2 pt-1 border-t border-border/50">
          <button
            type="button"
            data-testid="toast-clipboard-add-btn"
            onClick={() => {
              openAddDialogWithRequest({ url: toast.clipboardUrl! });
              onDismiss();
            }}
            className="gradient-btn h-7 px-3 text-xs font-semibold flex-1 rounded-control inline-flex items-center justify-center gap-1"
          >
            <Plus className="w-3.5 h-3.5" />
            <span>Add Download</span>
          </button>
          <button
            type="button"
            onClick={onDismiss}
            className="glass-btn h-7 px-2.5 text-xs text-content-secondary hover:text-content-primary"
          >
            Dismiss
          </button>
        </div>
      </div>
    );
  }

  if (toast.type === 'error') {
    return (
      <div
        role="alert"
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
            type="button"
            aria-label="Dismiss notification"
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
      role="status"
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
          type="button"
          aria-label="Dismiss notification"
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
          type="button"
          onClick={handleOpenFile}
          className="glass-btn h-7 px-2.5 text-xs flex-1 text-content-primary hover:text-accent-primary"
        >
          <FileText className="w-3 h-3 mr-1" />
          <span>Open</span>
        </button>
        <button
          type="button"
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
