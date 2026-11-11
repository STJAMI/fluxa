import React, { useMemo, useRef } from 'react';
import { useVirtualizer } from '@tanstack/react-virtual';
import { DownloadCloud, Play, Pause, Trash2, X, Plus } from 'lucide-react';
import { useFluxaStore } from '../../store/useFluxaStore';
import { DownloadRow } from './DownloadRow';

export const DownloadList: React.FC = () => {
  const {
    downloads,
    downloadIds,
    activeFilter,
    searchQuery,
    selectedIds,
    compactDensity,
    selectDownload,
    clearSelection,
    openDrawer,
    pauseDownload,
    resumeDownload,
    retryDownload,
    deleteDownload,
    setAddDialogOpen,
  } = useFluxaStore();

  const parentRef = useRef<HTMLDivElement>(null);

  // Filter items based on activeFilter and searchQuery
  const filteredDownloads = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();

    return downloadIds
      .map((id) => downloads[id])
      .filter(Boolean)
      .filter((item) => {
        // Status filter
        if (activeFilter.type === 'status') {
          if (activeFilter.status === 'failed') {
            if (
              item.status !== 'failed' &&
              item.status !== 'needs_decision' &&
              item.status !== 'link_expired'
            ) {
              return false;
            }
          } else if (item.status !== activeFilter.status) {
            return false;
          }
        }

        // Category filter
        if (activeFilter.type === 'category' && item.category_id !== activeFilter.categoryId) {
          return false;
        }

        // Queue filter
        if (activeFilter.type === 'queue' && item.queue_id !== activeFilter.queueId) {
          return false;
        }

        // Search query
        if (q) {
          const matchName = item.file_name.toLowerCase().includes(q);
          const matchUrl = item.url.toLowerCase().includes(q);
          const matchTags = item.tags.some((t) => t.toLowerCase().includes(q));
          const matchNotes = item.notes.toLowerCase().includes(q);
          if (!matchName && !matchUrl && !matchTags && !matchNotes) return false;
        }

        return true;
      });
  }, [downloads, downloadIds, activeFilter, searchQuery]);

  // Virtualizer for 60fps scrolling across 1,000+ downloads
  const rowVirtualizer = useVirtualizer({
    count: filteredDownloads.length,
    getScrollElement: () => parentRef.current,
    estimateSize: () => (compactDensity ? 40 : 64),
    overscan: 12,
  });

  const handleRowSelect = (id: string, e: React.MouseEvent) => {
    const isMulti = e.ctrlKey || e.metaKey;
    const isRange = e.shiftKey;
    selectDownload(id, isMulti, isRange);
  };

  const handleBulkResume = async () => {
    for (const id of selectedIds) {
      await resumeDownload(id);
    }
  };

  const handleBulkPause = async () => {
    for (const id of selectedIds) {
      await pauseDownload(id);
    }
  };

  const handleBulkDelete = async () => {
    for (const id of selectedIds) {
      await deleteDownload(id, false);
    }
    clearSelection();
  };

  if (filteredDownloads.length === 0) {
    return (
      <div className="flex-1 flex flex-col items-center justify-center p-8 select-none">
        <div className="glass-card max-w-sm w-full p-8 flex flex-col items-center text-center shadow-glass">
          <div className="w-16 h-16 rounded-full bg-accent-primary/10 flex items-center justify-center mb-4 text-accent-primary">
            <DownloadCloud className="w-8 h-8" />
          </div>
          <h3 className="text-base font-semibold text-content-primary">
            {searchQuery ? 'No matching downloads' : 'No downloads in this view'}
          </h3>
          <p className="text-xs text-content-muted mt-1.5 mb-6">
            {searchQuery
              ? 'Try adjusting your search terms or filters.'
              : 'Paste a link, drag and drop URLs here, or click below.'}
          </p>
          <button
            onClick={() => setAddDialogOpen(true)}
            className="gradient-btn h-9 px-5 text-xs font-semibold rounded-control flex items-center gap-2"
          >
            <Plus className="w-4 h-4 stroke-[2.5]" />
            <span>Add Download</span>
          </button>
        </div>
      </div>
    );
  }

  return (
    <div className="flex-1 flex flex-col h-full overflow-hidden relative">
      {/* Table Column Headers */}
      <div className="h-8 border-b border-border bg-surface/50 flex items-center px-4 text-[10px] font-semibold text-content-muted uppercase tracking-wider select-none shrink-0">
        <div className="w-1/3 min-w-[220px] max-w-sm">File Name</div>
        <div className="flex-1 max-w-md px-4">Progress & Segments</div>
        <div className="w-48 text-right pr-3">Speed / ETA</div>
        <div className="w-20 text-right">Actions</div>
      </div>

      {/* Virtualized Container */}
      <div
        ref={parentRef}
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
            const item = filteredDownloads[virtualRow.index];
            if (!item) return null;

            return (
              <div
                key={item.id}
                style={{
                  position: 'absolute',
                  top: 0,
                  left: 0,
                  width: '100%',
                  height: `${virtualRow.size}px`,
                  transform: `translateY(${virtualRow.start}px)`,
                }}
              >
                <DownloadRow
                  item={item}
                  selected={selectedIds.includes(item.id)}
                  compact={compactDensity}
                  onSelect={(e) => handleRowSelect(item.id, e)}
                  onOpenDrawer={openDrawer}
                  onPause={pauseDownload}
                  onResume={resumeDownload}
                  onRetry={retryDownload}
                  onDelete={deleteDownload}
                />
              </div>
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
            onClick={handleBulkResume}
            className="glass-btn h-7 px-2.5 text-xs text-status-success hover:bg-status-success/15"
            title="Resume selected"
          >
            <Play className="w-3.5 h-3.5 mr-1" />
            <span>Resume</span>
          </button>

          <button
            onClick={handleBulkPause}
            className="glass-btn h-7 px-2.5 text-xs text-status-warning hover:bg-status-warning/15"
            title="Pause selected"
          >
            <Pause className="w-3.5 h-3.5 mr-1" />
            <span>Pause</span>
          </button>

          <button
            onClick={handleBulkDelete}
            className="glass-btn h-7 px-2.5 text-xs text-status-error hover:bg-status-error/15"
            title="Delete selected from list"
          >
            <Trash2 className="w-3.5 h-3.5 mr-1" />
            <span>Delete</span>
          </button>

          <button
            onClick={clearSelection}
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
