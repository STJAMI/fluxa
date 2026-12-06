import React, { useEffect, useState } from 'react';
import { RefreshCw, X } from 'lucide-react';
import { useFluxaStore } from '../../store/useFluxaStore';

export const RefreshLinkDialog: React.FC = () => {
  const dialog = useFluxaStore((s) => s.refreshLinkDialog);
  const closeDialog = useFluxaStore((s) => s.closeRefreshLinkDialog);
  const refreshExpiredLink = useFluxaStore((s) => s.refreshExpiredLink);

  const [newUrl, setNewUrl] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);

  useEffect(() => {
    if (dialog.isOpen) {
      setNewUrl(dialog.currentUrl || '');
      setError(null);
      setSubmitting(false);
    }
  }, [dialog.isOpen, dialog.currentUrl]);

  useEffect(() => {
    if (!dialog.isOpen) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && !submitting) {
        e.preventDefault();
        e.stopPropagation();
        closeDialog();
      }
    };
    window.addEventListener('keydown', onKeyDown, true);
    return () => window.removeEventListener('keydown', onKeyDown, true);
  }, [dialog.isOpen, submitting, closeDialog]);

  if (!dialog.isOpen || !dialog.downloadId) return null;

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = newUrl.trim();
    if (!/^https?:\/\//i.test(trimmed) && !/^ftp:\/\//i.test(trimmed)) {
      setError('Enter a valid http://, https://, or ftp:// URL.');
      return;
    }
    setError(null);
    setSubmitting(true);
    try {
      await refreshExpiredLink(dialog.downloadId!, trimmed);
      closeDialog();
    } catch {
      // Error toast is already displayed by store action
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 backdrop-blur-sm p-4 animate-in fade-in duration-150"
      onClick={() => !submitting && closeDialog()}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby="refresh-link-dialog-title"
        data-testid="refresh-link-dialog"
        className="w-full max-w-lg glass-panel rounded-card shadow-glass border border-border overflow-hidden animate-in zoom-in-95 duration-150"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-center justify-between px-5 py-3.5 border-b border-border bg-surface/50">
          <div className="flex items-center gap-2.5 min-w-0">
            <RefreshCw className="w-4 h-4 text-status-warning shrink-0" />
            <h2 id="refresh-link-dialog-title" className="text-sm font-semibold text-content-primary truncate">
              Refresh Expired Download Link
            </h2>
          </div>
          <button
            type="button"
            disabled={submitting}
            onClick={closeDialog}
            aria-label="Close refresh link dialog"
            className="glass-btn-sm h-7 w-7 p-0 rounded-control text-content-muted hover:text-content-primary"
          >
            <X className="w-4 h-4" />
          </button>
        </div>

        <form onSubmit={handleSubmit} noValidate>
          <div className="px-5 py-4 space-y-3">
            <p className="text-xs text-content-secondary leading-relaxed">
              The server link for <span className="font-semibold text-content-primary">{dialog.fileName}</span>{' '}
              expired. Paste a fresh download URL below to resume without losing existing progress.
            </p>
            <div>
              <label
                htmlFor="refresh-link-url"
                className="block text-[11px] font-medium text-content-secondary mb-1"
              >
                New Download URL
              </label>
              <input
                id="refresh-link-url"
                type="url"
                value={newUrl}
                onChange={(e) => {
                  setNewUrl(e.target.value);
                  if (error) setError(null);
                }}
                placeholder="https://example.com/fresh-signed-link"
                autoFocus
                className="w-full h-9 px-3 text-xs glass-input bg-surface border-border text-content-primary rounded-control focus:border-accent-primary font-mono"
              />
              {error && <p className="mt-1.5 text-[11px] text-status-error">{error}</p>}
            </div>
          </div>

          <div className="flex items-center justify-end gap-2 px-5 py-3.5 border-t border-border bg-surface/30">
            <button
              type="button"
              disabled={submitting}
              onClick={closeDialog}
              className="glass-btn h-8 px-3.5 text-xs text-content-secondary hover:text-content-primary"
            >
              Cancel
            </button>
            <button
              type="submit"
              disabled={submitting || !newUrl.trim()}
              className="gradient-btn h-8 px-4 text-xs font-semibold rounded-control"
            >
              {submitting ? 'Updating...' : 'Update & Resume'}
            </button>
          </div>
        </form>
      </div>
    </div>
  );
};
