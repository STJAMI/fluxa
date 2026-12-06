import React, { useRef, useCallback, useEffect } from 'react';
import { useVirtualizer } from '@tanstack/react-virtual';
import { DownloadCloud, Play, Pause, Trash2, X, Plus, RotateCcw } from 'lucide-react';
import { useShallow } from 'zustand/react/shallow';
import { useFluxaStore, getFilteredDownloadIds } from '../../store/useFluxaStore';
import { DownloadRow } from './DownloadRow';
import { DownloadId, DownloadItem } from '../../lib/types.gen';
import { QueueHeader } from '../queues/QueueHeader';

// ---------------------------------------------------------------------------
// RowWrapper: pulls ONE item from the store via a per-id selector.
// When only item X changes (progress_batch), only RowWrapper for X re-renders.
// All other rows are skipped by React's bailout inside React.memo.
// ---------------------------------------------------------------------------
interface RowWrapperProps {
  id: DownloadId;
  compact: boolean;
  start: number;
  size: number;
}

// Static action callbacks shared across all rows (avoids re-creating closures on mount)
const handleOpenDrawer = (targetId: string) => useFluxaStore.getState().openDrawer(targetId);
const handlePause = (targetId: string) => useFluxaStore.getState().pauseDownload(targetId);
const handleResume = (targetId: string) => useFluxaStore.getState().resumeDownload(targetId);
const handleRetry = (targetId: string) => useFluxaStore.getState().retryDownload(targetId);
const handleDelete = (targetId: string, deleteDisk: boolean) => useFluxaStore.getState().deleteDownload(targetId, deleteDisk);

const RowWrapper: React.FC<RowWrapperProps> = React.memo(({ id, compact, start, size }) => {
  const item = useFluxaStore(useCallback((s) => s.downloads[id] as DownloadItem | undefined, [id]));
  const selected = useFluxaStore(useCallback((s) => s.selectedIds.length > 0 && s.selectedIds.includes(id), [id]));

  const handleSelect = useCallback(
    (e: React.MouseEvent) => useFluxaStore.getState().selectDownload(id, e.ctrlKey || e.metaKey, e.shiftKey),
    [id]
  );

  if (!item) return null;

  return (
    <DownloadRow
      item={item}
      selected={selected}
      compact={compact}
      start={start}
      size={size}
      onSelect={handleSelect}
      onOpenDrawer={handleOpenDrawer}
      onPause={handlePause}
      onResume={handleResume}
      onRetry={handleRetry}
      onDelete={handleDelete}
    />
  );
});

// Static table column headers (memoized so virtual scrolling never re-renders header nodes)
const TableHeaders = React.memo(() => (
  <div
    role="row"
    className="h-8 border-b border-border bg-surface/50 flex items-center px-4 text-[10px] font-semibold text-content-muted uppercase tracking-wider select-none shrink-0"
  >
    <div role="columnheader" className="w-1/3 min-w-[180px] max-w-sm">File Name</div>
    <div role="columnheader" className="flex-1 min-w-[160px] max-w-md px-4">Progress &amp; Segments</div>
    <div role="columnheader" className="w-40 text-right pr-3">Speed / ETA</div>
    <div role="columnheader" className="w-24 shrink-0 text-right">
      <span className="sr-only">Actions</span>
    </div>
  </div>
));

// ---------------------------------------------------------------------------
// DownloadList: manages filtered IDs + virtualizer.
// Does NOT re-render on every progress_batch — it only watches ids/filter/search.
// ---------------------------------------------------------------------------
export const DownloadList: React.FC = () => {
  if (
    typeof window !== 'undefined' &&
    (import.meta.env.MODE === 'test' || import.meta.env.VITE_PREVIEW === 'true')
  ) {
    (window as any).__downloadListRenderCount = ((window as any).__downloadListRenderCount || 0) + 1;
  }
  // When viewing 'all' without search (the default/benchmark view),
  // return `s.downloadIds` directly by reference so DownloadList never
  // re-renders on progress ticks.
  const filteredIds = useFluxaStore(
    useShallow((s) => {
      if (s.activeFilter.type === 'all' && !s.searchQuery.trim()) {
        return s.downloadIds;
      }
      return getFilteredDownloadIds(s);
    })
  );

  const searchQuery = useFluxaStore((s) => s.searchQuery);
  const setSearchQuery = useFluxaStore((s) => s.setSearchQuery);
  const activeFilter = useFluxaStore((s) => s.activeFilter);
  const setActiveFilter = useFluxaStore((s) => s.setActiveFilter);
  const selectedIds = useFluxaStore((s) => s.selectedIds);
  const compactDensity = useFluxaStore((s) => s.compactDensity);
  const clearSelection = useFluxaStore((s) => s.clearSelection);
  const resumeDownload = useFluxaStore((s) => s.resumeDownload);
  const pauseDownload = useFluxaStore((s) => s.pauseDownload);
  const deleteDownload = useFluxaStore((s) => s.deleteDownload);
  const openConfirmDialog = useFluxaStore((s) => s.openConfirmDialog);
  const setAddDialogOpen = useFluxaStore((s) => s.setAddDialogOpen);

  const parentRef = useRef<HTMLDivElement>(null);

  // Virtualizer for 60 fps scrolling across 1,000+ downloads.
  const rowVirtualizer = useVirtualizer({
    count: filteredIds.length,
    getScrollElement: () => parentRef.current,
    estimateSize: () => (compactDensity ? 40 : 64),
    overscan: 5,
    useFlushSync: false,
  });

  // Re-measure cached row sizes immediately when density mode toggles
  useEffect(() => {
    rowVirtualizer.measure();
  }, [compactDensity, rowVirtualizer]);

  const handleListKeyDown = useCallback(
    (e: React.KeyboardEvent<HTMLDivElement>) => {
      if (e.altKey || (e.key !== 'ArrowDown' && e.key !== 'ArrowUp')) return;
      if (filteredIds.length === 0) return;

      const state = useFluxaStore.getState();
      const activeId = state.selectedIds[state.selectedIds.length - 1];
      const curIdx = activeId ? filteredIds.indexOf(activeId) : -1;
      let nextIdx = curIdx;
      if (e.key === 'ArrowDown') {
        nextIdx = curIdx < 0 ? 0 : Math.min(filteredIds.length - 1, curIdx + 1);
      } else {
        nextIdx = curIdx < 0 ? filteredIds.length - 1 : Math.max(0, curIdx - 1);
      }
      if (nextIdx === curIdx && curIdx !== -1) return;

      e.preventDefault();
      const nextId = filteredIds[nextIdx];
      state.selectDownload(nextId, false, e.shiftKey);
      rowVirtualizer.scrollToIndex(nextIdx, { align: 'auto' });
      requestAnimationFrame(() => {
        const el = parentRef.current?.querySelector(
          `[data-testid="download-row-${nextId}"]`
        ) as HTMLElement | null;
        el?.focus();
      });
    },
    [filteredIds, rowVirtualizer]
  );

  const handleBulkResume = async () => {
    const downloads = useFluxaStore.getState().downloads;
    for (const id of selectedIds) {
      const status = downloads[id]?.status;
      if (status === 'paused' || status === 'queued') {
        await resumeDownload(id);
      }
    }
  };

  const handleBulkPause = async () => {
    const downloads = useFluxaStore.getState().downloads;
    for (const id of selectedIds) {
      const status = downloads[id]?.status;
      if (status === 'downloading' || status === 'retrying' || status === 'probing') {
        await pauseDownload(id);
      }
    }
  };

  const handleBulkDelete = () => {
    const idsToDelete = [...selectedIds];
    if (idsToDelete.length === 0) return;
    const count = idsToDelete.length;
    openConfirmDialog({
      title: count > 1 ? `Remove ${count} downloads?` : 'Remove download?',
      message:
        count > 1
          ? `Remove ${count} selected downloads from the Fluxa list? Downloaded files on disk will be kept.`
          : 'Remove the selected download from the Fluxa list? Any downloaded file on disk will be kept.',
      confirmLabel: count > 1 ? `Remove ${count} items` : 'Remove',
      danger: true,
      onConfirm: async () => {
        for (const id of idsToDelete) {
          await deleteDownload(id, false);
        }
        clearSelection();
      },
    });
  };

  if (filteredIds.length === 0) {
    const hasSearch = searchQuery.trim().length > 0;
    const hasFilter = activeFilter.type !== 'all';

    return (
      <div className="flex-1 flex flex-col h-full overflow-hidden">
        {activeFilter.type === 'queue' && <QueueHeader queueId={activeFilter.queueId} />}
        <div className="flex-1 flex flex-col items-center justify-center p-8 select-none">
          <div className="glass-card max-w-sm w-full p-8 flex flex-col items-center text-center shadow-glass">
            <div className="w-16 h-16 rounded-full bg-accent-primary/10 flex items-center justify-center mb-4 text-accent-primary">
              <DownloadCloud className="w-8 h-8" />
            </div>
            <h3 className="text-base font-semibold text-content-primary">
              {hasSearch ? 'No matching downloads' : 'No downloads in this view'}
            </h3>
            <p className="text-xs text-content-muted mt-1.5 mb-6">
              {hasSearch
                ? 'Try adjusting your search terms or clearing the filter.'
                : hasFilter
                ? 'No items currently match this filter.'
                : 'Paste a link, drag and drop URLs here, or click below.'}
            </p>
            <div className="flex flex-wrap items-center justify-center gap-2">
              {hasSearch && (
                <button
                  type="button"
                  onClick={() => setSearchQuery('')}
                  className="glass-btn h-9 px-4 text-xs font-medium rounded-control text-content-primary flex items-center gap-1.5"
                >
                  <X className="w-3.5 h-3.5" />
                  <span>Clear Search</span>
                </button>
              )}
              {!hasSearch && hasFilter && (
                <button
                  type="button"
                  onClick={() => setActiveFilter({ type: 'all' })}
                  className="glass-btn h-9 px-4 text-xs font-medium rounded-control text-content-primary flex items-center gap-1.5"
                >
                  <RotateCcw className="w-3.5 h-3.5" />
                  <span>Show All Downloads</span>
                </button>
              )}
              <button
                type="button"
                onClick={() => setAddDialogOpen(true)}
                className="gradient-btn h-9 px-5 text-xs font-semibold rounded-control flex items-center gap-2"
              >
                <Plus className="w-4 h-4 stroke-[2.5]" />
                <span>Add Download</span>
              </button>
            </div>
          </div>
        </div>
      </div>
    );
  }

  return (
    <div
      role="grid"
      aria-label="Downloads list"
      aria-multiselectable="true"
      className="flex-1 flex flex-col h-full overflow-hidden relative min-w-0"
    >
      {activeFilter.type === 'queue' && <QueueHeader queueId={activeFilter.queueId} />}

      {/* Table Column Headers */}
      <div role="rowgroup">
        <TableHeaders />
      </div>

      {/* Virtualized Container */}
      <div
        ref={parentRef}
        role="rowgroup"
        onKeyDown={handleListKeyDown}
        data-testid="virtual-download-list"
        className="flex-1 overflow-y-auto overflow-x-hidden relative"
      >
        <div
          style={{
            height: `${rowVirtualizer.getTotalSize()}px`,
            width: '100%',
            position: 'relative',
          }}
        >
          {rowVirtualizer.getVirtualItems().map((virtualRow) => {
            const id = filteredIds[virtualRow.index];
            if (!id) return null;

            return (
              <RowWrapper
                key={id}
                id={id}
                compact={compactDensity}
                start={virtualRow.start}
                size={virtualRow.size}
              />
            );
          })}
        </div>
      </div>

      {/* Floating Bulk Actions Bar */}
      {selectedIds.length > 0 && (
        <div className="absolute bottom-4 left-1/2 -translate-x-1/2 z-30 glass-card px-4 py-2 flex items-center gap-3 shadow-glass border border-accent-primary/40 animate-in fade-in slide-in-from-bottom-2 duration-150">
          <span className="text-xs font-medium text-content-primary">
            {selectedIds.length} item{selectedIds.length > 1 ? 's' : ''} selected
          </span>

          <div className="h-4 w-px bg-border" />

          <button
            type="button"
            onClick={handleBulkResume}
            className="glass-btn h-7 px-2.5 text-xs text-status-success hover:bg-status-success/15"
            title="Resume selected"
          >
            <Play className="w-3.5 h-3.5 mr-1" />
            <span>Resume</span>
          </button>

          <button
            type="button"
            onClick={handleBulkPause}
            className="glass-btn h-7 px-2.5 text-xs text-status-warning hover:bg-status-warning/15"
            title="Pause selected"
          >
            <Pause className="w-3.5 h-3.5 mr-1" />
            <span>Pause</span>
          </button>

          <button
            type="button"
            onClick={handleBulkDelete}
            className="glass-btn h-7 px-2.5 text-xs text-status-error hover:bg-status-error/15"
            title="Delete selected from list"
          >
            <Trash2 className="w-3.5 h-3.5 mr-1" />
            <span>Delete</span>
          </button>

          <button
            type="button"
            onClick={clearSelection}
            aria-label="Clear selection"
            className="glass-btn h-7 w-7 p-0 rounded-control text-content-muted hover:text-content-primary"
            title="Clear selection (Esc)"
          >
            <X className="w-3.5 h-3.5" />
          </button>
        </div>
      )}
    </div>
  );
};
