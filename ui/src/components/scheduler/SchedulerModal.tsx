import React, { useState, useEffect } from 'react';
import {
  X,
  Calendar,
  Clock,
  Moon,
  Info,
  Check,
  AlertCircle,
  ListOrdered,
  Power,
} from 'lucide-react';
import { useFluxaStore } from '../../store/useFluxaStore';
import { ScheduleConfig, FinishScheduleAction } from '../../lib/types.gen';
import {
  DAY_NAMES,
  validateScheduleForm,
  computeNextRunPreview,
  isOvernightWindow,
} from './schedulerUtils';

export const SchedulerModal: React.FC = () => {
  const open = useFluxaStore((s) => s.schedulerOpen);
  const setSchedulerOpen = useFluxaStore((s) => s.setSchedulerOpen);
  const activeQueueId = useFluxaStore((s) => s.activeSchedulerQueueId);
  const queues = useFluxaStore((s) => s.queues);
  const schedules = useFluxaStore((s) => s.schedules);
  const upsertSchedule = useFluxaStore((s) => s.upsertSchedule);

  const [selectedQueueId, setSelectedQueueId] = useState<string>('main');
  const [enabled, setEnabled] = useState(false);
  const [startTime, setStartTime] = useState('22:00');
  const [stopTime, setStopTime] = useState('06:00');
  const [hasStopTime, setHasStopTime] = useState(true);
  const [daysOfWeek, setDaysOfWeek] = useState<number[]>([1, 2, 3, 4, 5]);
  const [actionOnFinish, setActionOnFinish] = useState<'none' | 'exit_app' | 'sleep' | 'hibernate' | 'shutdown'>('none');
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [successNotice, setSuccessNotice] = useState(false);
  const prevOpenRef = React.useRef(false);

  // When modal opens (transition) or activeQueueId changes, select that queue — do not reset on background queue updates
  useEffect(() => {
    const wasOpen = prevOpenRef.current;
    prevOpenRef.current = open;
    if (!open) return;
    if (!wasOpen || activeQueueId) {
      const qId = activeQueueId || (queues.length > 0 ? queues[0].id : 'main');
      setSelectedQueueId(qId);
      setError(null);
      setSuccessNotice(false);
    } else if (queues.length > 0 && !queues.some((q) => q.id === selectedQueueId)) {
      setSelectedQueueId(queues[0].id);
    }
  }, [open, activeQueueId, queues, selectedQueueId]);

  useEffect(() => {
    if (!open) return;
    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        setSchedulerOpen(false);
      }
    };
    window.addEventListener('keydown', handleKeyDown, true);
    return () => window.removeEventListener('keydown', handleKeyDown, true);
  }, [open, setSchedulerOpen]);

  // When selected queue changes, populate form from its linked schedule
  useEffect(() => {
    const q = queues.find((item) => item.id === selectedQueueId);
    if (!q) return;

    const linkedSchedule = q.schedule_id
      ? schedules.find((s) => s.id === q.schedule_id)
      : null;

    if (linkedSchedule) {
      setEnabled(linkedSchedule.enabled);
      setStartTime(linkedSchedule.start_time || '22:00');
      if (linkedSchedule.stop_time) {
        setStopTime(linkedSchedule.stop_time);
        setHasStopTime(true);
      } else {
        setStopTime('06:00');
        setHasStopTime(false);
      }
      setDaysOfWeek(linkedSchedule.days_of_week || [0, 1, 2, 3, 4, 5, 6]);
      const actType = (linkedSchedule.action_on_finish as any)?.type || 'none';
      setActionOnFinish(actType);
    } else {
      // Default template for unconfigured queue
      setEnabled(false);
      setStartTime('23:00');
      setStopTime('06:00');
      setHasStopTime(true);
      setDaysOfWeek([0, 1, 2, 3, 4, 5, 6]);
      setActionOnFinish('none');
    }
    setError(null);
  }, [selectedQueueId, queues, schedules]);

  if (!open) return null;

  const currentQueue = queues.find((q) => q.id === selectedQueueId) || queues[0] || null;
  const effectiveStopTime = hasStopTime ? stopTime : null;
  const isOvernight = isOvernightWindow(startTime, effectiveStopTime);
  const preview = computeNextRunPreview(startTime, effectiveStopTime, daysOfWeek, enabled);

  const toggleDay = (day: number) => {
    if (daysOfWeek.includes(day)) {
      setDaysOfWeek(daysOfWeek.filter((d) => d !== day));
    } else {
      setDaysOfWeek([...daysOfWeek, day].sort());
    }
    if (error) setError(null);
  };

  const handleSave = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!currentQueue) {
      setError('No download queue available to schedule.');
      return;
    }
    if (enabled) {
      const validationError = validateScheduleForm(startTime, effectiveStopTime, daysOfWeek);
      if (validationError) {
        setError(validationError);
        return;
      }
    }

    setSaving(true);
    setError(null);
    try {
      const scheduleId = currentQueue.schedule_id || `sched-${currentQueue.id}`;
      const scheduleConfig: ScheduleConfig = {
        id: scheduleId,
        name: `${currentQueue.name} Schedule`,
        start_time: startTime,
        stop_time: effectiveStopTime,
        days_of_week: daysOfWeek,
        repeat: true,
        action_on_finish: { type: actionOnFinish } as FinishScheduleAction,
        speed_limit_during_bps: null,
        enabled,
      };
      await upsertSchedule(scheduleConfig, currentQueue.id);
      setSuccessNotice(true);
      setTimeout(() => setSuccessNotice(false), 2000);
    } catch (err: any) {
      setError(err?.message || 'Failed to save schedule');
    } finally {
      setSaving(false);
    }
  };

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-labelledby="scheduler-modal-title"
      className="fixed inset-0 z-50 flex items-center justify-center p-4 bg-black/60 backdrop-blur-sm animate-in fade-in duration-150"
      onKeyDown={(e) => {
        if (e.key === 'Escape') setSchedulerOpen(false);
      }}
    >
      <div className="w-full max-w-lg glass-panel rounded-card shadow-glass border border-border p-6 text-xs text-content-primary max-h-[90vh] overflow-y-auto">
        {/* Header */}
        <div className="flex items-center justify-between pb-3.5 border-b border-border mb-4">
          <div className="flex items-center gap-2.5">
            <div className="w-7 h-7 rounded-control bg-accent-primary/15 text-accent-primary flex items-center justify-center">
              <Calendar className="w-4 h-4" />
            </div>
            <div>
              <h2 id="scheduler-modal-title" className="text-sm font-semibold">
                Download Scheduler
              </h2>
              <p className="text-[11px] text-content-muted">
                Configure automated start and stop windows per download queue
              </p>
            </div>
          </div>
          <button
            onClick={() => setSchedulerOpen(false)}
            className="text-content-muted hover:text-content-primary p-1 rounded-control hover:bg-surface-hover"
            aria-label="Close"
          >
            <X className="w-4 h-4" />
          </button>
        </div>

        {/* Queue Selector Tabs */}
        {queues.length > 1 && (
          <div className="flex gap-1.5 p-1 rounded-control bg-surface border border-border mb-4 overflow-x-auto">
            {queues.map((q) => (
              <button
                key={q.id}
                type="button"
                onClick={() => setSelectedQueueId(q.id)}
                className={`flex items-center gap-1.5 px-3 py-1.5 rounded-control text-xs transition-colors whitespace-nowrap ${
                  selectedQueueId === q.id
                    ? 'bg-accent-primary text-white dark:text-slate-950 font-semibold'
                    : 'text-content-secondary hover:text-content-primary hover:bg-surface-hover'
                }`}
              >
                <ListOrdered className="w-3.5 h-3.5" />
                <span>{q.name}</span>
              </button>
            ))}
          </div>
        )}

        <form onSubmit={handleSave} className="space-y-4">
          {/* Enable Toggle */}
          <div className="flex items-center justify-between p-3 rounded-control bg-surface border border-border">
            <div>
              <div className="font-semibold text-content-primary">
                Enable Schedule for {currentQueue?.name || 'Main Queue'}
              </div>
              <div className="text-[11px] text-content-muted">
                Automatically start and pause queued downloads during scheduled hours
              </div>
            </div>
            <label className="relative inline-flex items-center cursor-pointer">
              <input
                id="schedule-enable-toggle"
                aria-label="Enable queue schedule"
                type="checkbox"
                data-testid="schedule-enable-toggle"
                checked={enabled}
                onChange={(e) => setEnabled(e.target.checked)}
                className="sr-only peer"
              />
              <div className="w-9 h-5 bg-border peer-focus:outline-none rounded-full peer peer-checked:after:translate-x-full peer-checked:after:border-white after:content-[''] after:absolute after:top-[2px] after:left-[2px] after:bg-white after:border-gray-300 after:border after:rounded-full after:h-4 after:w-4 after:transition-all peer-checked:bg-accent-primary" />
            </label>
          </div>

          {/* Time Window Inputs */}
          <div className="grid grid-cols-2 gap-3">
            <div>
              <label htmlFor="sched-start-time" className="block font-medium text-content-secondary mb-1">
                Start Time (24h)
              </label>
              <div className="relative">
                <input
                  id="sched-start-time"
                  data-testid="sched-start-time-input"
                  type="time"
                  value={startTime}
                  onChange={(e) => {
                    setStartTime(e.target.value);
                    if (error) setError(null);
                  }}
                  className="w-full h-8 px-2.5 rounded-control bg-surface border border-border focus:border-accent-primary focus:ring-1 focus:ring-accent-primary outline-none font-mono text-xs"
                />
              </div>
            </div>

            <div>
              <div className="flex items-center justify-between mb-1">
                <label htmlFor="sched-stop-time" className="font-medium text-content-secondary">
                  Stop Time (Optional)
                </label>
                <label className="flex items-center gap-1 text-[11px] text-content-muted cursor-pointer">
                  <input
                    type="checkbox"
                    aria-label="Limit schedule window"
                    checked={hasStopTime}
                    onChange={(e) => setHasStopTime(e.target.checked)}
                    className="rounded"
                  />
                  <span>Limit window</span>
                </label>
              </div>
              <input
                id="sched-stop-time"
                data-testid="sched-stop-time-input"
                type="time"
                disabled={!hasStopTime}
                value={stopTime}
                onChange={(e) => {
                  setStopTime(e.target.value);
                  if (error) setError(null);
                }}
                className={`w-full h-8 px-2.5 rounded-control bg-surface border border-border focus:border-accent-primary focus:ring-1 focus:ring-accent-primary outline-none font-mono text-xs ${
                  !hasStopTime ? 'opacity-40 cursor-not-allowed' : ''
                }`}
              />
            </div>
          </div>

          {/* Overnight Window Badge */}
          {hasStopTime && isOvernight && (
            <div
              data-testid="overnight-window-banner"
              className="p-2.5 rounded-control bg-indigo-500/10 border border-indigo-500/20 text-indigo-600 dark:text-indigo-400 flex items-center gap-2"
            >
              <Moon className="w-4 h-4 shrink-0" />
              <span>
                <strong>Overnight Window:</strong> Runs across midnight from {startTime} to {stopTime} the next morning.
              </span>
            </div>
          )}

          {/* Days of Week */}
          <div>
            <label className="block font-medium text-content-secondary mb-1.5">
              Active Days of the Week
            </label>
            <div className="flex gap-1.5">
              {DAY_NAMES.map(({ day, label }) => {
                const selected = daysOfWeek.includes(day);
                return (
                  <button
                    key={day}
                    type="button"
                    aria-pressed={selected}
                    onClick={() => toggleDay(day)}
                    className={`flex-1 py-1.5 rounded-control text-xs font-semibold border transition-all ${
                      selected
                        ? 'bg-accent-primary text-white dark:text-slate-950 border-accent-primary'
                        : 'bg-surface text-content-secondary border-border hover:text-content-primary'
                    }`}
                  >
                    {label}
                  </button>
                );
              })}
            </div>
          </div>

          {/* Next Run Preview Box */}
          <div
            data-testid="next-run-preview-box"
            className="p-3 rounded-control bg-surface border border-border flex items-center justify-between"
          >
            <div className="flex items-center gap-2">
              <Clock className="w-4 h-4 text-accent-secondary" />
              <span className="font-semibold text-content-primary">{preview.statusText}</span>
            </div>
            {enabled && (
              <span
                className={`px-2 py-0.5 rounded-full text-[10px] font-semibold ${
                  preview.isActiveNow
                    ? 'bg-status-success/15 text-status-success'
                    : 'bg-surface text-content-muted border border-border'
                }`}
              >
                {preview.isActiveNow ? 'Active Now' : 'Scheduled'}
              </span>
            )}
          </div>

          {/* Window End Behavior Explanation */}
          <div className="p-3 rounded-control bg-surface-hover/50 border border-border text-content-secondary leading-relaxed">
            <div className="font-semibold text-content-primary mb-1 flex items-center gap-1.5">
              <Info className="w-3.5 h-3.5 text-accent-primary" />
              <span>End of Window Behavior</span>
            </div>
            When the schedule window ends, currently active downloads finish their current task, but no new queued downloads will start.
          </div>

          {/* Post-Queue Finish Action */}
          <div className="p-3 rounded-control bg-surface border border-border space-y-2">
            <label htmlFor="post-queue-action-select" className="text-[11px] font-semibold text-content-primary flex items-center justify-between">
              <span className="flex items-center gap-1.5">
                <Power className="w-3.5 h-3.5 text-accent-primary" />
                <span>When All Downloads Finish</span>
              </span>
              <span className="text-content-muted text-[10px]">
                {actionOnFinish === 'none' ? 'No action' : '60s countdown dialog'}
              </span>
            </label>
            <select
              id="post-queue-action-select"
              aria-label="When all downloads finish"
              data-testid="post-queue-action-select"
              value={actionOnFinish}
              onChange={(e) => setActionOnFinish(e.target.value as any)}
              className="w-full h-8 px-2.5 rounded-control bg-surface border border-border text-content-primary focus:outline-none focus:border-accent-primary text-xs"
            >
              <option value="none">None (keep Fluxa running)</option>
              <option value="exit_app">Exit Fluxa</option>
              <option value="sleep">Put computer to sleep</option>
              <option value="hibernate">Hibernate computer</option>
              <option value="shutdown">Shut down computer</option>
            </select>
            <p className="text-[10px] text-content-muted leading-tight">
              Sleep, hibernate, and shut down actions will show a 60-second countdown with an immediate Cancel button before executing.
            </p>
          </div>

          {/* Error & Success Notices */}
          {error && (
            <div
              data-testid="schedule-error-message"
              className="p-2.5 rounded-control bg-status-error/15 border border-status-error/30 text-status-error flex items-center gap-2 text-xs"
            >
              <AlertCircle className="w-4 h-4 shrink-0" />
              <span>{error}</span>
            </div>
          )}

          {successNotice && (
            <div className="p-2 rounded-control bg-status-success/15 border border-status-success/30 text-status-success flex items-center gap-2 text-xs">
              <Check className="w-3.5 h-3.5" />
              <span>Schedule updated successfully</span>
            </div>
          )}

          {/* Action Buttons */}
          <div className="flex justify-end gap-2 pt-2 border-t border-border">
            <button
              type="button"
              onClick={() => setSchedulerOpen(false)}
              className="px-3 py-1.5 rounded-control glass-btn hover:bg-surface-hover font-medium"
            >
              Close
            </button>
            <button
              type="submit"
              disabled={saving}
              data-testid="save-schedule-btn"
              className="px-4 py-1.5 rounded-control gradient-btn font-semibold text-white shadow-sm"
            >
              {saving ? 'Saving...' : 'Save Schedule'}
            </button>
          </div>
        </form>
      </div>
    </div>
  );
};
