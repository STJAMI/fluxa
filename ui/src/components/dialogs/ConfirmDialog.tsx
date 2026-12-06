import React, { useEffect, useState } from 'react';
import { AlertTriangle, X } from 'lucide-react';
import { useFluxaStore } from '../../store/useFluxaStore';

export const ConfirmDialog: React.FC = () => {
  const confirmDialog = useFluxaStore((s) => s.confirmDialog);
  const closeConfirmDialog = useFluxaStore((s) => s.closeConfirmDialog);
  const showErrorToast = useFluxaStore((s) => s.showErrorToast);
  const [submitting, setSubmitting] = useState(false);

  useEffect(() => {
    if (!confirmDialog.isOpen) {
      setSubmitting(false);
      return;
    }
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && !submitting) {
        e.preventDefault();
        e.stopPropagation();
        closeConfirmDialog();
      }
    };
    window.addEventListener('keydown', onKeyDown, true);
    return () => window.removeEventListener('keydown', onKeyDown, true);
  }, [confirmDialog.isOpen, submitting, closeConfirmDialog]);

  if (!confirmDialog.isOpen) return null;

  const handleConfirm = async () => {
    if (submitting) return;
    setSubmitting(true);
    try {
      await confirmDialog.onConfirm?.();
      closeConfirmDialog();
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      showErrorToast(msg || 'Action failed.', confirmDialog.title);
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 backdrop-blur-sm p-4 animate-in fade-in duration-150"
      onClick={() => !submitting && closeConfirmDialog()}
    >
      <div
        role="alertdialog"
        aria-modal="true"
        aria-labelledby="confirm-dialog-title"
        aria-describedby="confirm-dialog-desc"
        data-testid="confirm-dialog"
        className="w-full max-w-md glass-panel rounded-card shadow-glass border border-border overflow-hidden animate-in zoom-in-95 duration-150"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-center justify-between px-5 py-3.5 border-b border-border bg-surface/50">
          <div className="flex items-center gap-2.5">
            <AlertTriangle
              className={`w-4 h-4 shrink-0 ${
                confirmDialog.danger ? 'text-status-error' : 'text-status-warning'
              }`}
            />
            <h2 id="confirm-dialog-title" className="text-sm font-semibold text-content-primary">
              {confirmDialog.title}
            </h2>
          </div>
          <button
            type="button"
            disabled={submitting}
            onClick={closeConfirmDialog}
            aria-label="Close confirmation dialog"
            className="glass-btn-sm h-7 w-7 p-0 rounded-control text-content-muted hover:text-content-primary"
          >
            <X className="w-4 h-4" />
          </button>
        </div>

        <div className="px-5 py-4">
          <p id="confirm-dialog-desc" className="text-xs text-content-secondary leading-relaxed">
            {confirmDialog.message}
          </p>
        </div>

        <div className="flex items-center justify-end gap-2 px-5 py-3.5 border-t border-border bg-surface/30">
          <button
            type="button"
            disabled={submitting}
            onClick={closeConfirmDialog}
            data-testid="confirm-dialog-cancel"
            className="glass-btn h-8 px-3.5 text-xs text-content-secondary hover:text-content-primary"
          >
            Cancel
          </button>
          <button
            type="button"
            disabled={submitting}
            onClick={handleConfirm}
            data-testid="confirm-dialog-confirm"
            className={`h-8 px-4 text-xs font-semibold rounded-control transition-colors ${
              confirmDialog.danger
                ? 'bg-status-error text-white hover:opacity-90 disabled:opacity-50'
                : 'gradient-btn'
            }`}
          >
            {submitting ? 'Working...' : confirmDialog.confirmLabel}
          </button>
        </div>
      </div>
    </div>
  );
};
