import React, { useCallback, useState } from 'react';
import { motion, useReducedMotion } from 'framer-motion';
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
  Plus,
} from 'lucide-react';
import { useFluxaStore, FilterKind, DEFAULT_SIDEBAR_COUNTS } from '../../store/useFluxaStore';
import { APP_NAME } from '../../lib/brand.gen';
import { QueueDialog } from '../dialogs/QueueDialog';

interface SidebarNavItemProps {
  active: boolean;
  onClick: () => void;
  title: string;
  icon: React.ReactNode;
  label: string;
  badge?: React.ReactNode;
  sidebarCollapsed: boolean;
  shouldReduceMotion: boolean;
  testId?: string;
  dropHighlighted?: boolean;
  onDragOver?: (e: React.DragEvent) => void;
  onDragLeave?: (e: React.DragEvent) => void;
  onDrop?: (e: React.DragEvent) => void;
}

const SidebarNavItem: React.FC<SidebarNavItemProps> = ({
  active,
  onClick,
  title,
  icon,
  label,
  badge,
  sidebarCollapsed,
  shouldReduceMotion,
  testId,
  dropHighlighted = false,
  onDragOver,
  onDragLeave,
  onDrop,
}) => {
  return (
    <button
      type="button"
      onClick={onClick}
      onDragOver={onDragOver}
      onDragLeave={onDragLeave}
      onDrop={onDrop}
      aria-current={active ? 'page' : undefined}
      aria-label={sidebarCollapsed ? label : undefined}
      title={title}
      data-testid={testId}
      className={`relative w-full flex items-center justify-between px-2.5 py-1.5 rounded-control text-xs transition-colors duration-150 outline-none focus-visible:ring-2 focus-visible:ring-accent-primary focus-visible:ring-offset-2 focus-visible:ring-offset-base ${
        dropHighlighted
          ? 'ring-2 ring-accent-primary bg-accent-primary/15 text-content-primary font-semibold'
          : active
          ? 'font-semibold text-content-primary sidebar-item-active'
          : 'font-medium text-content-secondary hover:text-content-primary hover:bg-surface-hover/60'
      }`}
    >
      {active && (
        <motion.div
          layoutId={shouldReduceMotion ? undefined : 'active-sidebar-pill'}
          transition={{ duration: 0.15, ease: 'easeOut' }}
          className="absolute inset-0 rounded-control bg-accent-primary/[0.10] dark:bg-accent-primary/[0.16] pointer-events-none"
        >
          <div className="absolute left-0 top-1 bottom-1 w-[3px] rounded-full bg-gradient-accent" />
        </motion.div>
      )}
      <div className="relative z-10 flex items-center gap-2.5 truncate">
        {icon}
        {!sidebarCollapsed && <span>{label}</span>}
      </div>
      {!sidebarCollapsed && badge && <div className="relative z-10">{badge}</div>}
    </button>
  );
};

export const Sidebar: React.FC = React.memo(() => {
  const categories = useFluxaStore((s) => s.categories);
  const queues = useFluxaStore((s) => s.queues);
  const activeFilter = useFluxaStore((s) => s.activeFilter);
  const setActiveFilter = useFluxaStore((s) => s.setActiveFilter);
  const sidebarCollapsed = useFluxaStore((s) => s.sidebarCollapsed);
  const toggleSidebar = useFluxaStore((s) => s.toggleSidebar);
  const activeCount = useFluxaStore((s) => s.activeCount);
  const sidebarCounts = useFluxaStore((s) => s.sidebarCounts);
  const reduceMotionSetting = useFluxaStore((s) => s.settings.reduce_motion);

  const prefersReduced = useReducedMotion();
  const shouldReduceMotion = Boolean(prefersReduced || reduceMotionSetting);

  const counts = sidebarCounts || DEFAULT_SIDEBAR_COUNTS;
  const schedules = useFluxaStore((s) => s.schedules);
  const setSchedulerOpen = useFluxaStore((s) => s.setSchedulerOpen);
  const moveDownloadToQueue = useFluxaStore((s) => s.moveDownloadToQueue);
  const createQueue = useFluxaStore((s) => s.createQueue);
  const [createQueueOpen, setCreateQueueOpen] = useState(false);
  const [dragOverQueueId, setDragOverQueueId] = useState<string | null>(null);

  const isInternalDownloadDrag = (e: React.DragEvent) =>
    Array.from(e.dataTransfer.types || []).includes('application/fluxa-download-id');

  const getCategoryCount = useCallback(
    (catId: string) => counts.categoryCounts?.[catId] || 0,
    [counts]
  );
  const getQueueCount = useCallback(
    (queueId: string) => counts.queueCounts?.[queueId] || 0,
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
    switch (catId.replace(/^cat-/, '')) {
      case 'compressed': return <Archive className="w-4 h-4 text-amber-400" />;
      case 'documents': return <FileText className="w-4 h-4 text-blue-400" />;
      case 'music': return <Music className="w-4 h-4 text-pink-400" />;
      case 'video': return <Film className="w-4 h-4 text-purple-400" />;
      case 'programs': return <Binary className="w-4 h-4 text-emerald-400" />;
      case 'torrents': return <Layers className="w-4 h-4 text-cyan-400" />;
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
            type="button"
            onClick={toggleSidebar}
            aria-label={sidebarCollapsed ? 'Expand sidebar' : 'Collapse sidebar'}
            className="glass-btn h-7 w-7 p-0 rounded-control text-content-muted hover:text-content-primary shrink-0"
            title={sidebarCollapsed ? 'Expand sidebar' : 'Collapse sidebar'}
          >
            {sidebarCollapsed ? <ChevronRight className="w-3.5 h-3.5" /> : <ChevronLeft className="w-3.5 h-3.5" />}
          </button>
        </div>

        {/* Navigation Sections */}
        <nav aria-label="Downloads navigation">
        {/* Status Section */}
        <div className="p-2 space-y-0.5">
          <SidebarNavItem
            active={isFilterActive({ type: 'all' })}
            onClick={() => setActiveFilter({ type: 'all' })}
            title="All Downloads"
            label="All Downloads"
            icon={<Inbox className="w-4 h-4 shrink-0" />}
            badge={
              <span className="font-mono text-[11px] px-1.5 py-0.5 rounded-full bg-surface text-content-muted border border-border">
                {counts.all}
              </span>
            }
            sidebarCollapsed={sidebarCollapsed}
            shouldReduceMotion={shouldReduceMotion}
          />

          <SidebarNavItem
            active={isFilterActive({ type: 'status', status: 'downloading' })}
            onClick={() => setActiveFilter({ type: 'status', status: 'downloading' })}
            title="Downloading"
            label="Downloading"
            icon={<ArrowDownCircle className={`w-4 h-4 shrink-0 ${activeCount > 0 ? 'text-accent-secondary' : ''}`} />}
            badge={
              <span
                className={`font-mono text-[11px] px-1.5 py-0.5 rounded-full border border-border ${
                  counts.downloading > 0
                    ? 'bg-accent-primary/20 text-accent-primary font-semibold'
                    : 'bg-surface text-content-muted'
                }`}
              >
                {counts.downloading}
              </span>
            }
            sidebarCollapsed={sidebarCollapsed}
            shouldReduceMotion={shouldReduceMotion}
          />

          <SidebarNavItem
            active={isFilterActive({ type: 'status', status: 'queued' })}
            onClick={() => setActiveFilter({ type: 'status', status: 'queued' })}
            title="Queued"
            label="Queued"
            icon={<Clock className="w-4 h-4 shrink-0" />}
            badge={
              <span className="font-mono text-[11px] px-1.5 py-0.5 rounded-full bg-surface text-content-muted border border-border">
                {counts.queued}
              </span>
            }
            sidebarCollapsed={sidebarCollapsed}
            shouldReduceMotion={shouldReduceMotion}
          />

          <SidebarNavItem
            active={isFilterActive({ type: 'status', status: 'completed' })}
            onClick={() => setActiveFilter({ type: 'status', status: 'completed' })}
            title="Completed"
            label="Completed"
            icon={<CheckCircle2 className="w-4 h-4 shrink-0 text-status-success" />}
            badge={
              <span className="font-mono text-[11px] px-1.5 py-0.5 rounded-full bg-surface text-content-muted border border-border">
                {counts.completed}
              </span>
            }
            sidebarCollapsed={sidebarCollapsed}
            shouldReduceMotion={shouldReduceMotion}
          />

          <SidebarNavItem
            active={isFilterActive({ type: 'status', status: 'failed' })}
            onClick={() => setActiveFilter({ type: 'status', status: 'failed' })}
            title="Failed"
            label="Failed"
            icon={<AlertCircle className="w-4 h-4 shrink-0 text-status-error" />}
            badge={
              <span
                className={`font-mono text-[11px] px-1.5 py-0.5 rounded-full border border-border ${
                  counts.failed > 0
                    ? 'bg-status-error/20 text-status-error font-semibold'
                    : 'bg-surface text-content-muted'
                }`}
              >
                {counts.failed}
              </span>
            }
            sidebarCollapsed={sidebarCollapsed}
            shouldReduceMotion={shouldReduceMotion}
          />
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
                <SidebarNavItem
                  key={cat.id}
                  active={active}
                  onClick={() => setActiveFilter({ type: 'category', categoryId: cat.id })}
                  title={cat.name}
                  label={cat.name}
                  icon={getCategoryIcon(cat.id)}
                  badge={
                    count > 0 ? (
                      <span className="font-mono text-[10px] text-content-muted">
                        {count}
                      </span>
                    ) : undefined
                  }
                  sidebarCollapsed={sidebarCollapsed}
                  shouldReduceMotion={shouldReduceMotion}
                />
              );
            })}
          </div>
        </div>

        {/* Queues Section */}
        {queues.length > 0 && (
          <div className="p-2 pt-1 border-t border-border">
            {!sidebarCollapsed ? (
              <div className="flex items-center justify-between px-2.5 py-1 text-[10px] font-semibold tracking-wider uppercase text-content-muted">
                <span>Queues</span>
                <button
                  type="button"
                  onClick={() => setCreateQueueOpen(true)}
                  data-testid="create-queue-btn"
                  title="Create New Queue"
                  aria-label="Create New Queue"
                  className="p-0.5 rounded text-content-muted hover:text-content-primary hover:bg-surface-hover"
                >
                  <Plus className="w-3.5 h-3.5" />
                </button>
              </div>
            ) : (
              <div className="flex justify-center py-1">
                <button
                  type="button"
                  onClick={() => setCreateQueueOpen(true)}
                  data-testid="create-queue-btn"
                  title="Create New Queue"
                  aria-label="Create New Queue"
                  className="glass-btn-sm h-7 w-7 p-0 rounded-control text-content-muted hover:text-content-primary"
                >
                  <Plus className="w-3.5 h-3.5" />
                </button>
              </div>
            )}
            <div className="space-y-0.5">
              {queues.map((q) => {
                const active = isFilterActive({ type: 'queue', queueId: q.id });
                const count = getQueueCount(q.id);
                return (
                  <SidebarNavItem
                    key={q.id}
                    active={active}
                    dropHighlighted={dragOverQueueId === q.id}
                    onClick={() => setActiveFilter({ type: 'queue', queueId: q.id })}
                    title={q.name}
                    label={q.name}
                    icon={<ListOrdered className="w-4 h-4 shrink-0 text-content-muted" />}
                    badge={
                      count > 0 ? (
                        <span className="font-mono text-[10px] text-content-muted">
                          {count}
                        </span>
                      ) : undefined
                    }
                    onDragOver={(e) => {
                      if (!isInternalDownloadDrag(e)) return;
                      e.preventDefault();
                      e.stopPropagation();
                      e.dataTransfer.dropEffect = 'move';
                      if (dragOverQueueId !== q.id) setDragOverQueueId(q.id);
                    }}
                    onDragLeave={(e) => {
                      if (!isInternalDownloadDrag(e)) return;
                      e.stopPropagation();
                      if (dragOverQueueId === q.id) setDragOverQueueId(null);
                    }}
                    onDrop={(e) => {
                      if (!isInternalDownloadDrag(e)) return;
                      e.preventDefault();
                      e.stopPropagation();
                      setDragOverQueueId(null);
                      const dlId = e.dataTransfer.getData('application/fluxa-download-id');
                      if (dlId) {
                        moveDownloadToQueue(dlId, q.id);
                      }
                    }}
                    sidebarCollapsed={sidebarCollapsed}
                    shouldReduceMotion={shouldReduceMotion}
                  />
                );
              })}
            </div>
          </div>
        )}
        </nav>
      </div>

      <QueueDialog
        open={createQueueOpen}
        onClose={() => setCreateQueueOpen(false)}
        onSave={async (name, parallel) => {
          await createQueue(name, parallel);
        }}
      />

      {/* Bottom scheduler trigger (accessible in both expanded and collapsed sidebar states) */}
      <button
        type="button"
        onClick={() => setSchedulerOpen(true)}
        data-testid="sidebar-scheduler-row"
        aria-label={sidebarCollapsed ? 'Open Scheduler' : undefined}
        title="Scheduler"
        className={`border-t border-border text-[11px] text-content-secondary hover:text-content-primary hover:bg-surface-hover/60 flex items-center select-none transition-colors outline-none focus-visible:ring-2 focus-visible:ring-accent-primary ${
          sidebarCollapsed ? 'p-3 justify-center' : 'p-3 justify-between'
        }`}
      >
        <div className="flex items-center gap-1.5">
          <Calendar className="w-3.5 h-3.5 text-accent-primary shrink-0" />
          {!sidebarCollapsed && <span className="font-medium">Scheduler</span>}
        </div>
        {!sidebarCollapsed &&
          (schedules.some((s) => s.enabled) ? (
            <span className="font-mono text-[10px] text-accent-primary px-1.5 py-0.5 rounded bg-accent-primary/10 font-semibold">
              Active
            </span>
          ) : (
            <span className="font-mono text-[10px] text-content-muted px-1.5 py-0.5 rounded bg-surface border border-border">
              Configure
            </span>
          ))}
      </button>
    </aside>
  );
});
