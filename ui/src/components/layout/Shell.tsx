import React, { useEffect, useState } from 'react';
import { TopBar } from './TopBar';
import { Sidebar } from './Sidebar';
import { StatusBar } from './StatusBar';
import { useFluxaStore } from '../../store/useFluxaStore';
import { DownloadCloud } from 'lucide-react';

interface ShellProps {
  children: React.ReactNode;
}

export const Shell: React.FC<ShellProps> = React.memo(({ children }) => {
  const init = useFluxaStore((s) => s.init);
  const initialized = useFluxaStore((s) => s.initialized);
  const selectAll = useFluxaStore((s) => s.selectAll);
  const clearSelection = useFluxaStore((s) => s.clearSelection);
  const closeDrawer = useFluxaStore((s) => s.closeDrawer);
  const setAddDialogOpen = useFluxaStore((s) => s.setAddDialogOpen);
  const openAddDialogWithRequest = useFluxaStore((s) => s.openAddDialogWithRequest);
  const setSettingsOpen = useFluxaStore((s) => s.setSettingsOpen);
  const selectedIds = useFluxaStore((s) => s.selectedIds);
  const deleteDownload = useFluxaStore((s) => s.deleteDownload);

  const [isDraggingOver, setIsDraggingOver] = useState(false);

  useEffect(() => {
    if (!initialized) {
      init();
    }
  }, [init, initialized]);

  // Global keyboard shortcuts
  useEffect(() => {
    const handleKeyDown = (e: KeyboardEvent) => {
      // Ctrl+N / Cmd+N -> Open Add Dialog
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'n') {
        e.preventDefault();
        setAddDialogOpen(true);
      }
      // Ctrl+, -> Open Settings
      if ((e.ctrlKey || e.metaKey) && e.key === ',') {
        e.preventDefault();
        setSettingsOpen(true);
      }
      // Ctrl+A -> Select all
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'a' && !(e.target instanceof HTMLInputElement || e.target instanceof HTMLTextAreaElement)) {
        e.preventDefault();
        selectAll();
      }
      // Escape -> Close drawer or clear selection (priority order: modal dialogs handle themselves, then drawer, then selection)
      if (e.key === 'Escape') {
        const state = useFluxaStore.getState();
        if (state.addDialogOpen || state.settingsOpen || state.schedulerOpen || state.siteGrabberOpen || state.statsOpen) {
          return;
        }
        if (state.activeDrawerId) {
          closeDrawer();
        } else if (state.selectedIds.length > 0) {
          clearSelection();
        }
      }
      // Delete -> Delete selected downloads
      if (e.key === 'Delete' && selectedIds.length > 0 && !(e.target instanceof HTMLInputElement || e.target instanceof HTMLTextAreaElement)) {
        e.preventDefault();
        for (const id of selectedIds) {
          deleteDownload(id, false);
        }
      }
    };

    window.addEventListener('keydown', handleKeyDown);
    return () => window.removeEventListener('keydown', handleKeyDown);
  }, [selectAll, clearSelection, closeDrawer, setAddDialogOpen, setSettingsOpen, selectedIds, deleteDownload]);

  // Drag and drop handlers (ignore internal DownloadRow drags so queue DnD never triggers overlay)
  const isInternalRowDrag = (e: React.DragEvent) =>
    Array.from(e.dataTransfer.types || []).includes('application/fluxa-download-id');

  const handleDragOver = (e: React.DragEvent) => {
    if (isInternalRowDrag(e)) return;
    e.preventDefault();
    e.stopPropagation();
    setIsDraggingOver(true);
  };

  const handleDragLeave = (e: React.DragEvent) => {
    if (isInternalRowDrag(e)) return;
    e.preventDefault();
    e.stopPropagation();
    if (e.currentTarget.contains(e.relatedTarget as Node)) return;
    setIsDraggingOver(false);
  };

  const handleDrop = async (e: React.DragEvent) => {
    if (isInternalRowDrag(e)) return;
    e.preventDefault();
    e.stopPropagation();
    setIsDraggingOver(false);

    const files = Array.from(e.dataTransfer.files || []);
    const torrentFile = files.find((f) => f.name.toLowerCase().endsWith('.torrent'));
    if (torrentFile) {
      try {
        const buffer = await torrentFile.arrayBuffer();
        const bytes = new Uint8Array(buffer);
        let binary = '';
        const chunkSize = 8192;
        for (let i = 0; i < bytes.length; i += chunkSize) {
          const chunk = bytes.subarray(i, i + chunkSize);
          binary += String.fromCharCode.apply(null, chunk as unknown as number[]);
        }
        openAddDialogWithRequest({
          url: torrentFile.name,
          file_name: torrentFile.name.replace(/\.torrent$/i, ''),
          media_type: 'torrent',
          torrent_bytes_b64: btoa(binary),
        });
      } catch (err) {
        console.error('[Shell] Failed to read dropped .torrent file:', err);
      }
      return;
    }

    const rawText = (e.dataTransfer.getData('text/uri-list') || e.dataTransfer.getData('text/plain') || '').trim();
    const firstLine = rawText.split(/\r?\n/).find((l) => l.trim() && !l.trim().startsWith('#'))?.trim();
    if (
      firstLine &&
      (firstLine.startsWith('http://') ||
        firstLine.startsWith('https://') ||
        firstLine.startsWith('ftp://') ||
        firstLine.startsWith('magnet:'))
    ) {
      openAddDialogWithRequest({ url: firstLine });
    }
  };

  return (
    <div
      onDragOver={handleDragOver}
      onDragLeave={handleDragLeave}
      onDrop={handleDrop}
      className="relative flex flex-col h-screen w-screen overflow-hidden bg-base text-content-primary border border-border rounded-none"
    >
      {/* Ambient background depth blobs */}
      <div className="absolute inset-0 overflow-hidden pointer-events-none z-0">
        <div className="absolute -top-32 -left-32 w-96 h-96 rounded-full bg-accent-primary opacity-5 blur-3xl animate-blob-drift" />
        <div className="absolute top-1/3 -right-32 w-96 h-96 rounded-full bg-accent-secondary opacity-5 blur-3xl animate-blob-drift-reverse" />
        <div className="absolute -bottom-32 left-1/3 w-96 h-96 rounded-full bg-accent-primary opacity-5 blur-3xl" />
      </div>

      {/* Top Header */}
      <TopBar />

      {/* Main Content Area */}
      <div className="flex-1 flex overflow-hidden relative z-10">
        <Sidebar />
        <main className="flex-1 flex flex-col overflow-hidden relative bg-surface isolate">
          {/* Visually hidden H1 inside main landmark for accessibility */}
          <h1 className="sr-only">Fluxa Download Manager</h1>
          {children}
        </main>
      </div>

      {/* Bottom Status Bar */}
      <StatusBar />

      {/* Full-window Drag-and-drop overlay */}
      {isDraggingOver && (
        <div className="absolute inset-0 z-50 bg-base/80 backdrop-blur-md border-2 border-dashed border-accent-primary flex flex-col items-center justify-center pointer-events-none animate-in fade-in duration-150">
          <div className="glass-card p-8 flex flex-col items-center text-center shadow-glass-glow">
            <DownloadCloud className="w-16 h-16 text-accent-secondary animate-bounce mb-3" />
            <h2 className="text-lg font-bold text-content-primary">Drop URLs or torrent files to download</h2>
            <p className="text-xs text-content-muted mt-1">Fluxa will capture and inspect the target</p>
          </div>
        </div>
      )}
    </div>
  );
});
