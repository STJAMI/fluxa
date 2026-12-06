import React, { useEffect, useState, useRef } from 'react';
import { AlertTriangle, X } from 'lucide-react';
import { useFluxaStore } from '../../store/useFluxaStore';

export const CountdownDialog: React.FC = () => {
  const countdownActive = useFluxaStore((s) => s.countdownActive);
  const countdownAction = useFluxaStore((s) => s.countdownAction);
  const countdownSecondsRemaining = useFluxaStore((s) => s.countdownSecondsRemaining);
  const cancelCountdown = useFluxaStore((s) => s.cancelCountdown);

  const [secondsLeft, setSecondsLeft] = useState<number>(60);
  const totalSecondsRef = useRef<number>(60);
  const cancelButtonRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (countdownActive) {
      const initial = countdownSecondsRemaining > 0 ? countdownSecondsRemaining : 60;
      setSecondsLeft(initial);
      totalSecondsRef.current = initial;
      cancelButtonRef.current?.focus();

      const timer = setInterval(() => {
        setSecondsLeft((prev) => {
          if (prev <= 1) {
            clearInterval(timer);
            return 0;
          }
          return prev - 1;
        });
      }, 1000);

      return () => clearInterval(timer);
    }
  }, [countdownActive, countdownSecondsRemaining]);

  useEffect(() => {
    if (!countdownActive) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        cancelCountdown();
      }
    };
    window.addEventListener('keydown', onKeyDown, true);
    return () => window.removeEventListener('keydown', onKeyDown, true);
  }, [countdownActive, cancelCountdown]);

  if (!countdownActive) return null;

  const actionType = (countdownAction as any)?.type || 'power action';
  let actionName = 'Power action';
  if (actionType === 'sleep') actionName = 'Sleep computer';
  else if (actionType === 'hibernate') actionName = 'Hibernate computer';
  else if (actionType === 'shutdown') actionName = 'Shut down computer';
  else if (actionType === 'exit_app') actionName = 'Exit Fluxa';
  else if (actionType === 'run_command') actionName = 'Run custom command';

  const percent = Math.max(0, Math.min(100, (secondsLeft / totalSecondsRef.current) * 100));

  return (
    <div
      role="alertdialog"
      aria-modal="true"
      aria-labelledby="countdown-dialog-title"
      aria-describedby="countdown-dialog-desc"
      className="fixed inset-0 z-[100] flex items-center justify-center p-4 bg-black/70 backdrop-blur-md animate-in fade-in duration-150"
    >
      <div className="w-full max-w-md glass-panel rounded-card shadow-glass border border-status-warning/40 p-6 text-xs text-content-primary">
        <div className="flex items-start gap-3.5 mb-4">
          <div className="w-10 h-10 rounded-full bg-status-warning/15 border border-status-warning/30 text-status-warning flex items-center justify-center shrink-0">
            <AlertTriangle className="w-5 h-5" />
          </div>
          <div className="flex-1">
            <h2 id="countdown-dialog-title" className="text-base font-semibold text-content-primary">
              Scheduled Action in Progress
            </h2>
            <p id="countdown-dialog-desc" className="text-xs text-content-secondary mt-1">
              All scheduled queue downloads have completed. Fluxa will initiate <span className="font-semibold text-content-primary underline">{actionName}</span> in:
            </p>
          </div>
        </div>

        {/* Big countdown display */}
        <div className="my-6 text-center">
          <div
            data-testid="countdown-seconds-display"
            className="text-4xl font-mono font-bold text-accent-primary tracking-tight"
          >
            {secondsLeft}s
          </div>
          {/* Progress bar */}
          <div className="w-full h-2 rounded-full bg-surface border border-border mt-3 overflow-hidden">
            <div
              className="h-full bg-gradient-to-r from-accent-primary to-accent-secondary motion-safe:transition-all motion-safe:duration-1000 ease-linear"
              style={{ width: `${percent}%` }}
            />
          </div>
        </div>

        {/* Action Controls */}
        <div className="flex items-center justify-between pt-3 border-t border-border">
          <span className="text-[11px] text-content-muted">
            Press <kbd className="px-1 py-0.5 rounded bg-surface border border-border font-mono text-[10px]">Esc</kbd> to cancel
          </span>
          <button
            ref={cancelButtonRef}
            type="button"
            data-testid="cancel-countdown-btn"
            onClick={cancelCountdown}
            className="px-4 py-2 rounded-control bg-status-error hover:bg-status-error/90 text-white font-semibold text-xs flex items-center gap-1.5 shadow-sm focus:outline-none focus:ring-2 focus:ring-status-error"
          >
            <X className="w-4 h-4" />
            Cancel Action
          </button>
        </div>
      </div>
    </div>
  );
};
