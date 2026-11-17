import React, { useCallback } from 'react';
import {
  Inbox,
  ArrowDownCircle,
  Clock,
  CheckCircle2,
  AlertCircle,
  Archive,
  FileText,
  Music,
  Film,
  Binary,
  Layers,
  Folder,
  ChevronLeft,
  ChevronRight,
  ListOrdered,
  Calendar,
} from 'lucide-react';
import { useFluxaStore, FilterKind, DEFAULT_SIDEBAR_COUNTS } from '../../store/useFluxaStore';
import { APP_NAME } from '../../lib/brand.gen';

export const Sidebar: React.FC = React.memo(() => {
  const categories = useFluxaStore((s) => s.categories);
  const queues = useFluxaStore((s) => s.queues);
  const activeFilter = useFluxaStore((s) => s.activeFilter);
  const setActiveFilter = useFluxaStore((s) => s.setActiveFilter);
  const sidebarCollapsed = useFluxaStore((s) => s.sidebarCollapsed);
  const toggleSidebar = useFluxaStore((s) => s.toggleSidebar);
  const activeCount = useFluxaStore((s) => s.activeCount);
  const sidebarCounts = useFluxaStore((s) => s.sidebarCounts);

  const counts = sidebarCounts || DEFAULT_SIDEBAR_COUNTS;
  const getCategoryCount = useCallback(
    (catId: string) => counts.categoryCounts?.[catId] || 0,
    [counts]
  );

  const isFilterActive = (filter: FilterKind) => {
    if (filter.type !== activeFilter.type) return false;
    if (filter.type === 'status' && activeFilter.type === 'status') {
      return filter.status === activeFilter.status;
    }
    if (filter.type === 'category' && activeFilter.type === 'category') {
      return filter.categoryId === activeFilter.categoryId;
    }
    if (filter.type === 'queue' && activeFilter.type === 'queue') {
      return filter.queueId === activeFilter.queueId;
    }
    return true;
  };

  const getCategoryIcon = (catId: string) => {
    switch (catId) {
      case 'cat-compressed': return <Archive className="w-4 h-4 text-amber-400" />;
      case 'cat-documents': return <FileText className="w-4 h-4 text-blue-400" />;
      case 'cat-music': return <Music className="w-4 h-4 text-pink-400" />;
      case 'cat-video': return <Film className="w-4 h-4 text-purple-400" />;
      case 'cat-programs': return <Binary className="w-4 h-4 text-emerald-400" />;
      case 'cat-torrents': return <Layers className="w-4 h-4 text-cyan-400" />;
      default: return <Folder className="w-4 h-4 text-content-muted" />;
    }
  };

  return (
    <aside
      className={`h-full border-r border-border bg-surface backdrop-blur-glass transition-all duration-200 select-none flex flex-col justify-between shrink-0 z-10 ${
        sidebarCollapsed ? 'w-16' : 'w-56'
      }`}
    >
      {/* Top: Logo & Main Filters */}
      <div className="flex flex-col flex-1 overflow-y-auto overflow-x-hidden">
        {/* Brand Header */}
        <div className="h-14 flex items-center justify-between px-3.5 border-b border-border">
          <div className="flex items-center gap-2.5 overflow-hidden">
            <div
              data-testid="sidebar-logo"
              className="w-7 h-7 rounded-control bg-accent-primary/15 border border-accent-primary/30 flex items-center justify-center shrink-0 shadow-glass-sm text-accent-primary"
            >
              <svg
                className="w-4 h-4 text-accent-primary"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="2.5"
                strokeLinecap="round"
                strokeLinejoin="round"
              >
                <path d="M12 3v13m0 0l-4-4m4 4l4-4" />
                <path d="M4 17v2a2 2 0 002 2h12a2 2 0 002-2v-2" />
              </svg>
            </div>
            {!sidebarCollapsed && (
              <span className="font-bold text-sm tracking-tight text-gradient">
                {APP_NAME}
              </span>
            )}
          </div>

          <button
            onClick={toggleSidebar}
            className="glass-btn h-7 w-7 p-0 rounded-control text-content-muted hover:text-content-primary shrink-0"
            title={sidebarCollapsed ? 'Expand sidebar' : 'Collapse sidebar'}
          >
            {sidebarCollapsed ? <ChevronRight className="w-3.5 h-3.5" /> : <ChevronLeft className="w-3.5 h-3.5" />}
          </button>
        </div>

        {/* Status Section */}
        <div className="p-2 space-y-0.5">
          <button
            onClick={() => setActiveFilter({ type: 'all' })}
            className={`w-full flex items-center justify-between px-2.5 py-1.5 rounded-control text-xs transition-colors ${
              isFilterActive({ type: 'all' })
                ? 'bg-accent-primary/15 text-accent-primary font-medium'
                : 'text-content-secondary hover:text-content-primary hover:bg-surface-hover'
            }`}
            title="All Downloads"
          >
            <div className="flex items-center gap-2.5 truncate">
              <Inbox className="w-4 h-4 shrink-0" />
              {!sidebarCollapsed && <span>All Downloads</span>}
            </div>
            {!sidebarCollapsed && (
              <span className="font-mono text-[11px] px-1.5 py-0.5 rounded-full bg-surface text-content-muted border border-border">
                {counts.all}
              </span>
            )}
          </button>

          <button
            onClick={() => setActiveFilter({ type: 'status', status: 'downloading' })}
            className={`w-full flex items-center justify-between px-2.5 py-1.5 rounded-control text-xs transition-colors ${
              isFilterActive({ type: 'status', status: 'downloading' })
                ? 'bg-accent-primary/15 text-accent-primary font-medium'
                : 'text-content-secondary hover:text-content-primary hover:bg-surface-hover'
            }`}
            title="Downloading"
          >
            <div className="flex items-center gap-2.5 truncate">
              <ArrowDownCircle className={`w-4 h-4 shrink-0 ${activeCount > 0 ? 'text-accent-secondary' : ''}`} />
              {!sidebarCollapsed && <span>Downloading</span>}
            </div>
            {!sidebarCollapsed && (
              <span className={`font-mono text-[11px] px-1.5 py-0.5 rounded-full border border-border ${
                counts.downloading > 0 ? 'bg-accent-primary/20 text-accent-primary' : 'bg-surface text-content-muted'
              }`}>
                {counts.downloading}
              </span>
            )}
          </button>

          <button
            onClick={() => setActiveFilter({ type: 'status', status: 'queued' })}
            className={`w-full flex items-center justify-between px-2.5 py-1.5 rounded-control text-xs transition-colors ${
              isFilterActive({ type: 'status', status: 'queued' })
                ? 'bg-accent-primary/15 text-accent-primary font-medium'
                : 'text-content-secondary hover:text-content-primary hover:bg-surface-hover'
            }`}
            title="Queued"
          >
            <div className="flex items-center gap-2.5 truncate">
              <Clock className="w-4 h-4 shrink-0" />
              {!sidebarCollapsed && <span>Queued</span>}
            </div>
            {!sidebarCollapsed && (
              <span className="font-mono text-[11px] px-1.5 py-0.5 rounded-full bg-surface text-content-muted border border-border">
                {counts.queued}
              </span>
            )}
          </button>

          <button
            onClick={() => setActiveFilter({ type: 'status', status: 'completed' })}
            className={`w-full flex items-center justify-between px-2.5 py-1.5 rounded-control text-xs transition-colors ${
              isFilterActive({ type: 'status', status: 'completed' })
                ? 'bg-status-success/15 text-status-success font-medium'
                : 'text-content-secondary hover:text-content-primary hover:bg-surface-hover'
            }`}
            title="Completed"
          >
            <div className="flex items-center gap-2.5 truncate">
              <CheckCircle2 className="w-4 h-4 shrink-0 text-status-success" />
              {!sidebarCollapsed && <span>Completed</span>}
            </div>
            {!sidebarCollapsed && (
              <span className="font-mono text-[11px] px-1.5 py-0.5 rounded-full bg-surface text-content-muted border border-border">
                {counts.completed}
              </span>
            )}
          </button>

          <button
            onClick={() => setActiveFilter({ type: 'status', status: 'failed' })}
            className={`w-full flex items-center justify-between px-2.5 py-1.5 rounded-control text-xs transition-colors ${
              isFilterActive({ type: 'status', status: 'failed' })
                ? 'bg-status-error/15 text-status-error font-medium'
                : 'text-content-secondary hover:text-content-primary hover:bg-surface-hover'
            }`}
            title="Failed"
          >
            <div className="flex items-center gap-2.5 truncate">
              <AlertCircle className="w-4 h-4 shrink-0 text-status-error" />
              {!sidebarCollapsed && <span>Failed</span>}
            </div>
            {!sidebarCollapsed && (
              <span className={`font-mono text-[11px] px-1.5 py-0.5 rounded-full border border-border ${
                counts.failed > 0 ? 'bg-status-error/20 text-status-error' : 'bg-surface text-content-muted'
              }`}>
                {counts.failed}
              </span>
            )}
          </button>
        </div>

        {/* Categories Section */}
        <div className="p-2 pt-1 border-t border-border">
          {!sidebarCollapsed && (
            <div className="px-2.5 py-1 text-[10px] font-semibold tracking-wider uppercase text-content-muted">
              Categories
            </div>
          )}
          <div className="space-y-0.5">
            {categories.map((cat) => {
              const active = isFilterActive({ type: 'category', categoryId: cat.id });
              const count = getCategoryCount(cat.id);
              return (
                <button
                  key={cat.id}
                  onClick={() => setActiveFilter({ type: 'category', categoryId: cat.id })}
                  className={`w-full flex items-center justify-between px-2.5 py-1.5 rounded-control text-xs transition-colors ${
                    active
                      ? 'bg-accent-primary/15 text-accent-primary font-medium'
                      : 'text-content-secondary hover:text-content-primary hover:bg-surface-hover'
                  }`}
                  title={cat.name}
                >
                  <div className="flex items-center gap-2.5 truncate">
                    {getCategoryIcon(cat.id)}
                    {!sidebarCollapsed && <span>{cat.name}</span>}
                  </div>
                  {!sidebarCollapsed && count > 0 && (
                    <span className="font-mono text-[10px] text-content-muted">
                      {count}
                    </span>
                  )}
                </button>
              );
            })}
          </div>
        </div>

        {/* Queues Section */}
        {queues.length > 0 && (
          <div className="p-2 pt-1 border-t border-border">
            {!sidebarCollapsed && (
              <div className="px-2.5 py-1 text-[10px] font-semibold tracking-wider uppercase text-content-muted">
                Queues
              </div>
            )}
            <div className="space-y-0.5">
              {queues.map((q) => {
                const active = isFilterActive({ type: 'queue', queueId: q.id });
                return (
                  <button
                    key={q.id}
                    onClick={() => setActiveFilter({ type: 'queue', queueId: q.id })}
                    className={`w-full flex items-center justify-between px-2.5 py-1.5 rounded-control text-xs transition-colors ${
                      active
                        ? 'bg-accent-primary/15 text-accent-primary font-medium'
                        : 'text-content-secondary hover:text-content-primary hover:bg-surface-hover'
                    }`}
                    title={q.name}
                  >
                    <div className="flex items-center gap-2.5 truncate">
                      <ListOrdered className="w-4 h-4 shrink-0 text-content-muted" />
                      {!sidebarCollapsed && <span>{q.name}</span>}
                    </div>
                  </button>
                );
              })}
            </div>
          </div>
        )}
      </div>

      {/* Bottom info */}
      {!sidebarCollapsed && (
        <div
          data-testid="sidebar-scheduler-row"
          className="p-3 border-t border-border text-[11px] text-content-muted flex items-center justify-between select-none"
        >
          <div className="flex items-center gap-1.5">
            <Calendar className="w-3.5 h-3.5" />
            <span>Scheduler</span>
          </div>
          <span className="font-mono text-[10px] text-content-muted px-1.5 py-0.5 rounded bg-surface-base/50">
            Coming soon
          </span>
        </div>
      )}
    </aside>
  );
});
