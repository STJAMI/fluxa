import React, { useState } from 'react';
import {
  Play,
  Pause,
  Pencil,
  Trash2,
  ListOrdered,
  Calendar,
} from 'lucide-react';
import { useFluxaStore } from '../../store/useFluxaStore';
import { QueueDialog } from '../dialogs/QueueDialog';
import { DeleteQueueDialog } from '../dialogs/DeleteQueueDialog';

interface QueueHeaderProps {
  queueId: string;
}

export const QueueHeader: React.FC<QueueHeaderProps> = ({ queueId }) => {
  const queue = useFluxaStore((s) => s.queues.find((q) => q.id === queueId));
  const downloads = useFluxaStore((s) => s.downloads);
  const startQueue = useFluxaStore((s) => s.startQueue);
  const stopQueue = useFluxaStore((s) => s.stopQueue);
  const updateQueueMaxParallel = useFluxaStore((s) => s.updateQueueMaxParallel);
  const renameQueue = useFluxaStore((s) => s.renameQueue);
  const deleteQueue = useFluxaStore((s) => s.deleteQueue);
  const setSchedulerOpen = useFluxaStore((s) => s.setSchedulerOpen);
  const startedQueueIds = useFluxaStore((s) => s.startedQueueIds);
  const showErrorToast = useFluxaStore((s) => s.showErrorToast);

  const [renameOpen, setRenameOpen] = useState(false);
  const [deleteOpen, setDeleteOpen] = useState(false);

  if (!queue) return null;

  const handleQueueAction = async (fn: () => Promise<void>, title: string) => {
    try {
      await fn();
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      showErrorToast(msg || 'Queue action failed.', title);
    }
  };

  // Compute queue statistics
  let total = 0;
  let active = 0;
  let queued = 0;
  let paused = 0;
  let completed = 0;

  for (const item of Object.values(downloads)) {
    if (item.queue_id === queue.id) {
      total++;
      if (item.status === 'downloading' || item.status === 'probing') active++;
      else if (item.status === 'queued') queued++;
      else if (item.status === 'paused') paused++;
      else if (item.status === 'completed') completed++;
    }
  }

  const explicitState = startedQueueIds ? startedQueueIds[queue.id] : undefined;
  const queueState: 'running' | 'stopped' | 'idle' =
    active > 0 || explicitState === true
      ? 'running'
      : explicitState === false
      ? total > completed
        ? 'stopped'
        : 'idle'
      : queued > 0 || paused > 0
      ? 'stopped'
      : 'idle';

  const stateBadge = {
    running: {
      label: 'Running',
      color: 'bg-status-success/15 text-status-success border-status-success/30',
      dot: 'bg-status-success animate-pulse',
    },
    stopped: {
      label: 'Stopped',
      color: 'bg-status-warning/15 text-status-warning border-status-warning/30',
      dot: 'bg-status-warning',
    },
    idle: {
      label: 'Idle',
      color: 'bg-surface text-content-muted border-border',
      dot: 'bg-content-muted',
    },
  }[queueState];

  return (
    <>
      <div
        data-testid="queue-header"
        className="px-4 py-3 bg-surface/80 border-b border-border backdrop-blur-sm flex flex-wrap items-center justify-between gap-3 text-xs select-none"
      >
        {/* Left: Queue Title, State Badge, & Counts */}
        <div className="flex items-center gap-3">
          <div className="w-8 h-8 rounded-control bg-accent-primary/15 text-accent-primary flex items-center justify-center shrink-0">
            <ListOrdered className="w-4 h-4" />
          </div>
          <div>
            <div className="flex items-center gap-2">
              <h2 className="text-sm font-semibold text-content-primary">{queue.name}</h2>
              <span
                data-testid="queue-state-badge"
                className={`inline-flex items-center gap-1.5 px-2 py-0.5 rounded-full text-[10px] font-semibold border ${stateBadge.color}`}
              >
                <span className={`w-1.5 h-1.5 rounded-full ${stateBadge.dot}`} />
                <span>{stateBadge.label}</span>
              </span>
            </div>
            <div className="text-[11px] text-content-muted mt-0.5 flex items-center gap-2 font-mono">
              <span>{total} items</span>
              <span>•</span>
              <span className={active > 0 ? 'text-accent-primary font-semibold' : ''}>
                {active} active
              </span>
              <span>•</span>
              <span>{queued} queued</span>
              <span>•</span>
              <span>{completed} completed</span>
            </div>
          </div>
        </div>

        {/* Right: Controls (Start/Stop, Parallel Limit, Rename, Delete) */}
        <div className="flex items-center gap-2">
          {/* Start Queue button */}
          <button
            type="button"
            onClick={() => handleQueueAction(() => startQueue(queue.id), 'Start Queue Failed')}
            disabled={queueState === 'running'}
            data-testid="start-queue-btn"
            title={
              queueState === 'running'
                ? 'Queue is already running'
                : 'Start downloading queued items'
            }
            className={
              queueState === 'running'
                ? 'px-2.5 py-1.5 rounded-control glass-btn opacity-40 cursor-not-allowed text-content-muted flex items-center gap-1.5 border border-border'
                : 'px-2.5 py-1.5 rounded-control gradient-btn text-white font-medium flex items-center gap-1.5 shadow-sm'
            }
          >
            <Play className="w-3.5 h-3.5 fill-current" />
            <span>Start</span>
          </button>

          {/* Stop Queue button */}
          <button
            type="button"
            onClick={() => handleQueueAction(() => stopQueue(queue.id), 'Stop Queue Failed')}
            disabled={queueState !== 'running'}
            data-testid="stop-queue-btn"
            title={
              queueState !== 'running'
                ? 'Queue is not running'
                : 'Pause active downloads in this queue'
            }
            className={
              queueState === 'running'
                ? 'px-2.5 py-1.5 rounded-control bg-status-error/15 text-status-error hover:bg-status-error/25 flex items-center gap-1.5 border border-status-error/30 font-medium shadow-sm transition-colors'
                : 'px-2.5 py-1.5 rounded-control glass-btn opacity-40 cursor-not-allowed text-content-muted flex items-center gap-1.5 border border-border'
            }
          >
            <Pause className="w-3.5 h-3.5" />
            <span>Stop</span>
          </button>

          {/* Parallel limit selector */}
          <div className="flex items-center gap-1.5 ml-1 pl-2 border-l border-border">
            <span className="text-[11px] text-content-secondary">Parallel:</span>
            <select
              data-testid="queue-parallel-select"
              value={queue.max_parallel}
              onChange={(e) =>
                handleQueueAction(
                  () => updateQueueMaxParallel(queue.id, Number(e.target.value)),
                  'Update Queue Failed'
                )
              }
              aria-label="Max parallel downloads"
              className="h-7 px-2 rounded-control bg-surface border border-border text-[11px] font-medium text-content-primary focus:border-accent-primary focus:ring-1 focus:ring-accent-primary outline-none"
            >
              {Array.from({ length: 16 }, (_, i) => i + 1).map((n) => (
                <option key={n} value={n}>
                  {n}
                </option>
              ))}
            </select>
          </div>

          {/* Schedule button */}
          <button
            type="button"
            onClick={() => setSchedulerOpen(true, queue.id)}
            data-testid="queue-schedule-btn"
            title="Configure schedule for this queue"
            className="px-2.5 py-1.5 rounded-control glass-btn text-content-primary hover:bg-surface-hover hover:text-accent-primary flex items-center gap-1.5 border border-border"
          >
            <Calendar className="w-3.5 h-3.5 text-accent-primary" />
            <span>Schedule</span>
          </button>

          {/* Rename button */}
          <button
            type="button"
            onClick={() => setRenameOpen(true)}
            data-testid="rename-queue-btn"
            title="Rename queue"
            className="p-1.5 rounded-control glass-btn text-content-muted hover:text-content-primary hover:bg-surface-hover"
            aria-label="Rename queue"
          >
            <Pencil className="w-3.5 h-3.5" />
          </button>

          {/* Delete button (disabled for 'main') */}
          <button
            type="button"
            disabled={queue.id === 'main'}
            onClick={() => setDeleteOpen(true)}
            data-testid="delete-queue-btn"
            title={queue.id === 'main' ? 'Main Queue cannot be deleted' : 'Delete queue'}
            aria-label={queue.id === 'main' ? 'Main Queue cannot be deleted' : 'Delete queue'}
            className={`p-1.5 rounded-control glass-btn ${
              queue.id === 'main'
                ? 'opacity-30 cursor-not-allowed text-content-muted'
                : 'text-status-error hover:bg-status-error/15'
            }`}
          >
            <Trash2 className="w-3.5 h-3.5" />
          </button>
        </div>
      </div>

      <QueueDialog
        open={renameOpen}
        queueToEdit={queue}
        onClose={() => setRenameOpen(false)}
        onSave={async (name, maxParallel) => {
          await renameQueue(queue.id, name);
          if (maxParallel !== queue.max_parallel) {
            await updateQueueMaxParallel(queue.id, maxParallel);
          }
        }}
      />

      <DeleteQueueDialog
        open={deleteOpen}
        queue={queue}
        onClose={() => setDeleteOpen(false)}
        onConfirm={async () => {
          await deleteQueue(queue.id);
        }}
      />
    </>
  );
};
