import React, { useState, useEffect, useRef } from 'react';
import { X, ListOrdered } from 'lucide-react';
import { QueueConfig } from '../../lib/types.gen';

interface QueueDialogProps {
  open: boolean;
  queueToEdit?: QueueConfig | null;
  onClose: () => void;
  onSave: (name: string, maxParallel: number) => Promise<void>;
}

export const QueueDialog: React.FC<QueueDialogProps> = ({
  open,
  queueToEdit,
  onClose,
  onSave,
}) => {
  const [name, setName] = useState('');
  const [maxParallel, setMaxParallel] = useState(4);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (open) {
      setName(queueToEdit ? queueToEdit.name : '');
      setMaxParallel(queueToEdit ? queueToEdit.max_parallel : 4);
      setError(null);
      setSaving(false);
      setTimeout(() => inputRef.current?.focus(), 50);
    }
  }, [open, queueToEdit]);

  useEffect(() => {
    if (!open) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && !saving) {
        e.preventDefault();
        e.stopPropagation();
        onClose();
      }
    };
    window.addEventListener('keydown', onKeyDown, true);
    return () => window.removeEventListener('keydown', onKeyDown, true);
  }, [open, saving, onClose]);

  if (!open) return null;

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = name.trim();
    if (!trimmed) {
      setError('Queue name cannot be empty');
      return;
    }
    setSaving(true);
    try {
      await onSave(trimmed, maxParallel);
      onClose();
    } catch (err: any) {
      setError(err?.message || 'Failed to save queue');
    } finally {
      setSaving(false);
    }
  };

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-labelledby="queue-dialog-title"
      className="fixed inset-0 z-50 flex items-center justify-center p-4 bg-black/60 backdrop-blur-sm animate-in fade-in duration-150"
      onKeyDown={(e) => {
        if (e.key === 'Escape') onClose();
      }}
    >
      <div data-testid="queue-dialog" className="w-full max-w-md glass-panel rounded-card shadow-glass border border-border p-5 text-xs text-content-primary">
        <div className="flex items-center justify-between pb-3 border-b border-border mb-4">
          <div className="flex items-center gap-2">
            <div className="w-6 h-6 rounded bg-accent-primary/15 text-accent-primary flex items-center justify-center">
              <ListOrdered className="w-3.5 h-3.5" />
            </div>
            <h2 id="queue-dialog-title" className="text-sm font-semibold">
              {queueToEdit ? 'Rename Queue' : 'Create New Queue'}
            </h2>
          </div>
          <button
            onClick={onClose}
            className="text-content-muted hover:text-content-primary p-1 rounded-control hover:bg-surface-hover"
            aria-label="Close"
          >
            <X className="w-4 h-4" />
          </button>
        </div>

        <form onSubmit={handleSubmit} className="space-y-4">
          <div>
            <label htmlFor="queue-name-input" className="block text-content-secondary font-medium mb-1">
              Queue Name
            </label>
            <input
              id="queue-name-input"
              data-testid="queue-name-input"
              ref={inputRef}
              type="text"
              value={name}
              onChange={(e) => {
                setName(e.target.value);
                if (error) setError(null);
              }}
              placeholder="e.g. Media Downloads"
              maxLength={64}
              className="w-full h-8 px-2.5 rounded-control bg-surface border border-border focus:border-accent-primary focus:ring-1 focus:ring-accent-primary outline-none transition-colors"
            />
            {error && <p className="text-status-error text-[11px] mt-1">{error}</p>}
          </div>

          <div>
            <label htmlFor="queue-parallel-input" className="block text-content-secondary font-medium mb-1">
              Max Parallel Downloads (1 - 16)
            </label>
            <select
              id="queue-parallel-input"
              value={maxParallel}
              onChange={(e) => setMaxParallel(Number(e.target.value))}
              className="w-full h-8 px-2.5 rounded-control bg-surface border border-border focus:border-accent-primary focus:ring-1 focus:ring-accent-primary outline-none transition-colors"
            >
              {Array.from({ length: 16 }, (_, i) => i + 1).map((n) => (
                <option key={n} value={n}>
                  {n} {n === 1 ? 'download' : 'downloads'} at a time
                </option>
              ))}
            </select>
          </div>

          <div className="flex justify-end gap-2 pt-2 border-t border-border">
            <button
              type="button"
              onClick={onClose}
              className="px-3 py-1.5 rounded-control glass-btn hover:bg-surface-hover font-medium"
            >
              Cancel
            </button>
            <button
              type="submit"
              data-testid="save-queue-btn"
              disabled={saving}
              className="px-4 py-1.5 rounded-control gradient-btn font-semibold shadow-sm text-white"
            >
              {saving ? 'Saving...' : queueToEdit ? 'Save Changes' : 'Create Queue'}
            </button>
          </div>
        </form>
      </div>
    </div>
  );
};
