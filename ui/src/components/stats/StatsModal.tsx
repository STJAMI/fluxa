import React, { useEffect, useState, useMemo } from 'react';
import {
  X,
  BarChart3,
  HardDrive,
  CheckCircle2,
  Calendar,
  Activity,
  RefreshCw,
} from 'lucide-react';
import { useFluxaStore } from '../../store/useFluxaStore';
import { coreClient } from '../../lib/coreClient';
import { DownloadStatsSummary } from '../../lib/types.gen';
import { formatBytes, formatSpeed } from '../../lib/formatters';

function formatShortDay(isoDate: string): string {
  const parts = isoDate.split('-');
  if (parts.length !== 3) return isoDate;
  const d = new Date(Date.UTC(Number(parts[0]), Number(parts[1]) - 1, Number(parts[2])));
  if (Number.isNaN(d.getTime())) return isoDate;
  return d.toLocaleDateString(undefined, { weekday: 'short', timeZone: 'UTC' });
}

export const StatsModal: React.FC = () => {
  const open = useFluxaStore((s) => s.statsOpen);
  const setOpen = useFluxaStore((s) => s.setStatsOpen);
  const globalSpeedBps = useFluxaStore((s) => s.globalSpeedBps);
  const activeCount = useFluxaStore((s) => s.activeCount);

  const [summary, setSummary] = useState<DownloadStatsSummary | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const loadStats = async () => {
    setLoading(true);
    setError(null);
    try {
      const data = await coreClient.dispatch('get_stats');
      setSummary(data);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    if (open) {
      loadStats();
    }
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        setOpen(false);
      }
    };
    window.addEventListener('keydown', onKeyDown, true);
    return () => window.removeEventListener('keydown', onKeyDown, true);
  }, [open, setOpen]);

  const actualMaxDailyBytes = useMemo(() => {
    if (!summary || summary.daily_history.length === 0) return 0;
    return Math.max(0, ...summary.daily_history.map((d) => d.bytes_down));
  }, [summary]);
  const maxDailyScale = Math.max(1, actualMaxDailyBytes);

  const totalCategoryBytes = useMemo(() => {
    if (!summary) return 1;
    return Math.max(1, summary.category_breakdown.reduce((acc, c) => acc + c.total_bytes, 0));
  }, [summary]);

  if (!open) return null;

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 backdrop-blur-sm p-4"
      onClick={(e) => {
        if (e.target === e.currentTarget) setOpen(false);
      }}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby="stats-modal-title"
        data-testid="stats-modal"
        className="w-full max-w-2xl max-h-[85vh] flex flex-col glass-card bg-surface border border-border rounded-card shadow-2xl overflow-hidden"
      >
        {/* Header */}
        <div className="flex items-center justify-between px-5 py-3.5 border-b border-border shrink-0">
          <div className="flex items-center gap-2.5">
            <div className="w-8 h-8 rounded-control bg-accent-primary/15 border border-accent-primary/30 flex items-center justify-center text-accent-primary">
              <BarChart3 className="w-4 h-4" />
            </div>
            <div>
              <h2 id="stats-modal-title" className="text-sm font-bold text-content-primary">
                Download Statistics
              </h2>
              <p className="text-[11px] text-content-muted">
                Lifetime traffic, 7-day history, and category breakdown
              </p>
            </div>
          </div>

          <div className="flex items-center gap-1.5">
            <button
              type="button"
              onClick={loadStats}
              disabled={loading}
              aria-label="Refresh statistics"
              title="Refresh statistics"
              className="glass-btn h-8 w-8 p-0 rounded-control text-content-secondary hover:text-content-primary"
            >
              <RefreshCw className={`w-3.5 h-3.5 ${loading ? 'animate-spin' : ''}`} />
            </button>
            <button
              type="button"
              onClick={() => setOpen(false)}
              aria-label="Close Statistics"
              className="glass-btn h-8 w-8 p-0 rounded-control text-content-muted hover:text-content-primary"
            >
              <X className="w-4 h-4" />
            </button>
          </div>
        </div>

        {/* Body */}
        <div className="flex-1 overflow-y-auto p-5 space-y-5">
          {error && (
            <div
              role="alert"
              className="px-3 py-2 rounded-control border border-status-error/40 bg-status-error/10 text-status-error text-xs"
            >
              {error}
            </div>
          )}

          {loading && !summary ? (
            <div className="space-y-4 animate-pulse" aria-busy="true" aria-label="Loading statistics">
              <div className="grid grid-cols-2 sm:grid-cols-4 gap-3">
                {[0, 1, 2, 3].map((i) => (
                  <div key={i} className="h-16 rounded-control bg-base/50 border border-border" />
                ))}
              </div>
              <div className="h-44 rounded-control bg-base/40 border border-border" />
              <div className="h-32 rounded-control bg-base/40 border border-border" />
            </div>
          ) : (
            <>
              {/* KPI Cards */}
              <div className="grid grid-cols-2 sm:grid-cols-4 gap-3">
                <div data-testid="stats-kpi-total-bytes" className="p-3 rounded-control bg-base/50 border border-border">
                  <div className="flex items-center gap-1.5 text-[11px] text-content-muted mb-1">
                    <HardDrive className="w-3.5 h-3.5 text-accent-primary" />
                    <span>Total Downloaded</span>
                  </div>
                  <div className="font-mono text-sm font-bold text-content-primary">
                    {formatBytes(summary?.total_downloaded_bytes ?? 0)}
                  </div>
                </div>

                <div data-testid="stats-kpi-completed" className="p-3 rounded-control bg-base/50 border border-border">
                  <div className="flex items-center gap-1.5 text-[11px] text-content-muted mb-1">
                    <CheckCircle2 className="w-3.5 h-3.5 text-status-success" />
                    <span>Completed Files</span>
                  </div>
                  <div className="font-mono text-sm font-bold text-content-primary">
                    {summary?.total_completed_count ?? 0}
                  </div>
                </div>

                <div data-testid="stats-kpi-today" className="p-3 rounded-control bg-base/50 border border-border">
                  <div className="flex items-center gap-1.5 text-[11px] text-content-muted mb-1">
                    <Calendar className="w-3.5 h-3.5 text-accent-secondary" />
                    <span>Today&apos;s Traffic</span>
                  </div>
                  <div className="font-mono text-sm font-bold text-content-primary">
                    {formatBytes(summary?.today_bytes ?? 0)}
                  </div>
                  <div className="text-[10px] text-content-muted mt-0.5">
                    {summary?.today_count ?? 0} files
                  </div>
                </div>

                <div data-testid="stats-kpi-speed" className="p-3 rounded-control bg-base/50 border border-border">
                  <div className="flex items-center gap-1.5 text-[11px] text-content-muted mb-1">
                    <Activity className="w-3.5 h-3.5 text-status-warning" />
                    <span>Active Speed</span>
                  </div>
                  <div className="font-mono text-sm font-bold text-content-primary">
                    {formatSpeed(globalSpeedBps)}
                  </div>
                  <div className="text-[10px] text-content-muted mt-0.5">
                    {activeCount > 0
                      ? `${activeCount} active`
                      : `Peak: ${formatSpeed(summary?.peak_speed_bps ?? 0)}`}
                  </div>
                </div>
              </div>

              {/* 7-Day Traffic Bar Chart (Lightweight CSS/SVG) */}
              <div className="p-4 rounded-control bg-base/40 border border-border space-y-3">
                <div className="flex items-center justify-between">
                  <h3 className="text-xs font-semibold text-content-primary">Last 7 Days Traffic</h3>
                  <span className="text-[11px] font-mono text-content-muted">
                    Peak day: {formatBytes(actualMaxDailyBytes)}
                  </span>
                </div>

                <div
                  data-testid="stats-7day-chart"
                  className="grid grid-cols-7 gap-2 items-end h-32 pt-4"
                >
                  {(summary?.daily_history || []).map((day) => {
                    const pct = day.bytes_down > 0 ? Math.max(8, Math.round((day.bytes_down / maxDailyScale) * 100)) : 3;
                    return (
                      <div
                        key={day.date}
                        className="flex flex-col items-center justify-end h-full gap-1.5"
                        title={`${day.date}: ${formatBytes(day.bytes_down)} (${day.downloads_count} files)`}
                      >
                        <div className="w-full flex-1 flex items-end justify-center">
                          <div
                            className={`w-full max-w-[34px] rounded-t transition-all duration-300 ${
                              day.bytes_down > 0
                                ? 'bg-gradient-to-t from-accent-primary to-accent-secondary'
                                : 'bg-border/60'
                            }`}
                            style={{ height: `${pct}%` }}
                          />
                        </div>
                        <span className="text-[10px] font-mono text-content-muted">
                          {formatShortDay(day.date)}
                        </span>
                      </div>
                    );
                  })}
                </div>
              </div>

              {/* Category Breakdown */}
              <div className="p-4 rounded-control bg-base/40 border border-border space-y-3">
                <h3 className="text-xs font-semibold text-content-primary">Category Breakdown</h3>

                {!summary || summary.category_breakdown.length === 0 ? (
                  <p className="text-xs text-content-muted py-2">
                    No completed downloads recorded yet.
                  </p>
                ) : (
                  <div data-testid="stats-category-breakdown" className="space-y-2.5">
                    {summary.category_breakdown.map((cat) => {
                      const pct =
                        cat.total_bytes > 0
                          ? Math.max(4, Math.round((cat.total_bytes / totalCategoryBytes) * 100))
                          : 0;
                      return (
                        <div key={cat.category_id} className="space-y-1">
                          <div className="flex items-center justify-between text-xs">
                            <div className="flex items-center gap-2 min-w-0">
                              <span
                                className="w-2.5 h-2.5 rounded-full shrink-0"
                                style={{ backgroundColor: cat.color || '#7C5CFF' }}
                              />
                              <span className="font-medium text-content-primary truncate">
                                {cat.category_name}
                              </span>
                              <span className="text-[11px] text-content-muted">
                                ({cat.count} {cat.count === 1 ? 'file' : 'files'})
                              </span>
                            </div>
                            <span className="font-mono text-[11px] text-content-secondary shrink-0">
                              {formatBytes(cat.total_bytes)}
                            </span>
                          </div>
                          <div className="h-1.5 w-full rounded-full bg-surface overflow-hidden">
                            <div
                              className="h-full rounded-full transition-all duration-300"
                              style={{
                                width: `${pct}%`,
                                backgroundColor: cat.color || '#7C5CFF',
                              }}
                            />
                          </div>
                        </div>
                      );
                    })}
                  </div>
                )}
              </div>
            </>
          )}
        </div>
      </div>
    </div>
  );
};
