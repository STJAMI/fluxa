import React, { useEffect, useState } from 'react';
import { TopBar } from './TopBar';
import { Sidebar } from './Sidebar';
import { StatusBar } from './StatusBar';
import { useFluxaStore } from '../../store/useFluxaStore';
import { DownloadCloud } from 'lucide-react';

interface ShellProps {
  children: React.ReactNode;
}

export const Shell: React.FC<ShellProps> = ({ children }) => {
  const {
    init,
    initialized,
    selectAll,
    clearSelection,
    closeDrawer,
    setAddDialogOpen,
    setSettingsOpen,
    selectedIds,
    deleteDownload,
  } = useFluxaStore();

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
      // Escape -> Close drawer or clear selection
      if (e.key === 'Escape') {
        closeDrawer();
        clearSelection();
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

  // Drag and drop handlers
  const handleDragOver = (e: React.DragEvent) => {
    e.preventDefault();
    e.stopPropagation();
    setIsDraggingOver(true);
  };

  const handleDragLeave = (e: React.DragEvent) => {
    e.preventDefault();
    e.stopPropagation();
    if (e.currentTarget.contains(e.relatedTarget as Node)) return;
    setIsDraggingOver(false);
  };

  const handleDrop = (e: React.DragEvent) => {
    e.preventDefault();
    e.stopPropagation();
    setIsDraggingOver(false);

    const text = e.dataTransfer.getData('text/uri-list') || e.dataTransfer.getData('text/plain');
    if (text) {
      setAddDialogOpen(true);
    }
  };

  return (
    <div
      onDragOver={handleDragOver}
      onDragLeave={handleDragLeave}
      onDrop={handleDrop}
      className="relative flex flex-col h-screen w-screen overflow-hidden bg-base text-content-primary border border-border rounded-none"
    >
      {/* Top Header */}
      <TopBar />

      {/* Main Content Area */}
      <div className="flex-1 flex overflow-hidden relative">
        <Sidebar />
        <main className="flex-1 flex flex-col overflow-hidden relative bg-base/50">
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
};
