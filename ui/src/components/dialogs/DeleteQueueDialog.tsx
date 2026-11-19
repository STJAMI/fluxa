import React from 'react';
import { AlertTriangle, X } from 'lucide-react';
import { QueueConfig } from '../../lib/types.gen';

interface DeleteQueueDialogProps {
  open: boolean;
  queue: QueueConfig | null;
  onClose: () => void;
  onConfirm: () => Promise<void>;
}

export const DeleteQueueDialog: React.FC<DeleteQueueDialogProps> = ({
  open,
  queue,
  onClose,
  onConfirm,
}) => {
  const [deleting, setDeleting] = React.useState(false);

  if (!open || !queue) return null;

  const handleConfirm = async () => {
    setDeleting(true);
    try {
      await onConfirm();
      onClose();
    } finally {
      setDeleting(false);
    }
  };

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-labelledby="delete-queue-title"
      className="fixed inset-0 z-50 flex items-center justify-center p-4 bg-black/60 backdrop-blur-sm animate-in fade-in duration-150"
      onKeyDown={(e) => {
        if (e.key === 'Escape') onClose();
      }}
    >
      <div className="w-full max-w-sm glass-panel rounded-window shadow-glass border border-border p-5 text-xs text-content-primary">
        <div className="flex items-center justify-between pb-3 border-b border-border mb-3">
          <div className="flex items-center gap-2 text-status-warning">
            <AlertTriangle className="w-4 h-4" />
            <h2 id="delete-queue-title" className="text-sm font-semibold text-content-primary">
              Delete Queue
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

        <p className="text-content-secondary leading-relaxed mb-4">
          Are you sure you want to delete <strong className="text-content-primary">{queue.name}</strong>?
          All downloads currently in this queue will be moved to <strong className="text-content-primary">Main Queue</strong>.
        </p>

        <div className="flex justify-end gap-2 pt-2 border-t border-border">
          <button
            type="button"
            onClick={onClose}
            className="px-3 py-1.5 rounded-control glass-btn hover:bg-surface-hover font-medium"
          >
            Cancel
          </button>
          <button
            type="button"
            disabled={deleting}
            onClick={handleConfirm}
            className="px-3 py-1.5 rounded-control bg-status-error text-white font-semibold hover:bg-status-error/90 transition-colors"
          >
            {deleting ? 'Deleting...' : 'Delete & Move Downloads'}
          </button>
        </div>
      </div>
    </div>
  );
};
