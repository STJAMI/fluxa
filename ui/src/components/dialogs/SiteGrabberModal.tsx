import React, { useState, useEffect, useMemo, useRef } from 'react';
import {
  X,
  Globe,
  Search,
  Loader2,
  FolderOpen,
  CheckSquare,
  Square,
  Download,
  AlertCircle,
  ShieldCheck,
} from 'lucide-react';
import { useFluxaStore } from '../../store/useFluxaStore';
import { coreClient } from '../../lib/coreClient';
import { GrabbedFileCandidate, AddDownloadRequest } from '../../lib/types.gen';
import { formatBytes } from '../../lib/formatters';

type ExtensionPreset = 'all' | 'video' | 'audio' | 'archives' | 'documents' | 'images' | 'custom';

const PRESET_EXTENSIONS: Record<Exclude<ExtensionPreset, 'all' | 'custom'>, string[]> = {
  video: ['mp4', 'mkv', 'webm', 'mov', 'avi', 'm4v', 'flv'],
  audio: ['mp3', 'flac', 'wav', 'aac', 'ogg', 'm4a', 'opus'],
  archives: ['zip', 'rar', '7z', 'tar', 'gz', 'bz2', 'xz', 'iso'],
  documents: ['pdf', 'doc', 'docx', 'xls', 'xlsx', 'ppt', 'pptx', 'txt', 'csv', 'epub'],
  images: ['png', 'jpg', 'jpeg', 'webp', 'gif', 'svg', 'bmp', 'tiff'],
};

const PRESET_LABELS: Array<{ id: ExtensionPreset; label: string }> = [
  { id: 'all', label: 'All' },
  { id: 'video', label: 'Video' },
  { id: 'audio', label: 'Audio' },
  { id: 'archives', label: 'Archives' },
  { id: 'documents', label: 'Documents' },
  { id: 'images', label: 'Images' },
  { id: 'custom', label: 'Custom' },
];

export const SiteGrabberModal: React.FC = () => {
  const open = useFluxaStore((s) => s.siteGrabberOpen);
  const setOpen = useFluxaStore((s) => s.setSiteGrabberOpen);
  const settings = useFluxaStore((s) => s.settings);
  const queues = useFluxaStore((s) => s.queues);

  const [startUrl, setStartUrl] = useState('');
  const [maxDepth, setMaxDepth] = useState<number>(1);
  const [preset, setPreset] = useState<ExtensionPreset>('all');
  const [customExtensions, setCustomExtensions] = useState('');
  const [respectRobots, setRespectRobots] = useState(true);
  const [sameDomainOnly, setSameDomainOnly] = useState(true);

  const [results, setResults] = useState<GrabbedFileCandidate[]>([]);
  const [selectedUrls, setSelectedUrls] = useState<Set<string>>(new Set());
  const [filterQuery, setFilterQuery] = useState('');
  const [saveDir, setSaveDir] = useState('');
  const [queueId, setQueueId] = useState('main');

  const [isScanning, setIsScanning] = useState(false);
  const [isAdding, setIsAdding] = useState(false);
  const [hasScanned, setHasScanned] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const urlInputRef = useRef<HTMLInputElement>(null);
  const scanSeqRef = useRef(0);

  useEffect(() => {
    if (open) {
      setSaveDir(settings.default_download_dir || '');
      setQueueId(settings.default_queue_id || queues[0]?.id || 'main');
      setError(null);
      setTimeout(() => urlInputRef.current?.focus(), 30);
    } else {
      scanSeqRef.current += 1;
      setIsScanning(false);
    }
  }, [open, settings.default_download_dir, settings.default_queue_id, queues]);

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

  const resolvedExtensions = useMemo(() => {
    if (preset === 'all') return [];
    if (preset === 'custom') {
      return customExtensions
        .split(/[,\s;]+/)
        .map((s) => s.replace(/^\./, '').trim().toLowerCase())
        .filter(Boolean);
    }
    return PRESET_EXTENSIONS[preset];
  }, [preset, customExtensions]);

  const filteredResults = useMemo(() => {
    const q = filterQuery.trim().toLowerCase();
    if (!q) return results;
    return results.filter(
      (item) =>
        item.file_name.toLowerCase().includes(q) ||
        item.url.toLowerCase().includes(q)
    );
  }, [results, filterQuery]);

  if (!open) return null;

  const handleScan = async (e?: React.FormEvent) => {
    if (e) e.preventDefault();
    const trimmed = startUrl.trim();
    if (!trimmed) {
      setError('Enter a starting http:// or https:// URL to scan.');
      return;
    }
    if (!/^https?:\/\//i.test(trimmed)) {
      setError('Start URL must begin with http:// or https://.');
      return;
    }

    const seq = ++scanSeqRef.current;
    setIsScanning(true);
    setError(null);
    setHasScanned(false);

    try {
      const candidates = await coreClient.dispatch('preview_site_grabber', {
        start_url: trimmed,
        max_depth: Math.max(1, Math.min(3, maxDepth)),
        same_domain_only: sameDomainOnly,
        respect_robots_txt: respectRobots,
        include_patterns: [],
        exclude_patterns: [],
        allowed_extensions: resolvedExtensions,
        min_size_bytes: null,
        max_size_bytes: null,
        max_files: 500,
        concurrency: 4,
        politeness_delay_ms: 150,
      });
      if (scanSeqRef.current !== seq) return;
      const list = Array.isArray(candidates) ? candidates : [];
      setResults(list);
      setSelectedUrls(new Set(list.filter((c) => c.selected !== false).map((c) => c.url)));
      setHasScanned(true);
    } catch (err) {
      if (scanSeqRef.current !== seq) return;
      const msg = err instanceof Error ? err.message : String(err);
      setError(msg || 'Site crawl failed.');
    } finally {
      if (scanSeqRef.current === seq) {
        setIsScanning(false);
      }
    }
  };

  const toggleSelect = (url: string) => {
    setSelectedUrls((prev) => {
      const next = new Set(prev);
      if (next.has(url)) next.delete(url);
      else next.add(url);
      return next;
    });
  };

  const selectAllVisible = () => {
    setSelectedUrls((prev) => {
      const next = new Set(prev);
      for (const item of filteredResults) {
        next.add(item.url);
      }
      return next;
    });
  };

  const selectNoneVisible = () => {
    setSelectedUrls((prev) => {
      const next = new Set(prev);
      for (const item of filteredResults) {
        next.delete(item.url);
      }
      return next;
    });
  };

  const handleBrowseDir = async () => {
    try {
      const picked = await coreClient.pickFolder!(saveDir);
      if (picked) setSaveDir(picked);
    } catch {
      // ignore picker cancel
    }
  };

  const handleAddSelected = async () => {
    const chosen = results.filter((item) => selectedUrls.has(item.url));
    if (chosen.length === 0) return;

    setIsAdding(true);
    setError(null);
    try {
      const requests: AddDownloadRequest[] = chosen.map((item) => ({
        url: item.url,
        file_name: item.file_name,
        dir: saveDir.trim() || undefined,
        queue_id: queueId || undefined,
        category_id: item.category_id || undefined,
        start_mode: 'add_to_queue',
      }));
      await coreClient.dispatch('add_batch', { requests });
      setOpen(false);
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      setError(msg || 'Failed to add selected downloads.');
    } finally {
      setIsAdding(false);
    }
  };

  const selectedCount = results.filter((r) => selectedUrls.has(r.url)).length;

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
        aria-labelledby="site-grabber-title"
        data-testid="site-grabber-modal"
        className="w-full max-w-3xl max-h-[86vh] flex flex-col glass-card bg-surface border border-border rounded-card shadow-2xl overflow-hidden"
      >
        {/* Header */}
        <div className="flex items-center justify-between px-5 py-3.5 border-b border-border shrink-0">
          <div className="flex items-center gap-2.5">
            <div className="w-8 h-8 rounded-control bg-accent-primary/15 border border-accent-primary/30 flex items-center justify-center text-accent-primary">
              <Globe className="w-4 h-4" />
            </div>
            <div>
              <h2 id="site-grabber-title" className="text-sm font-bold text-content-primary">
                Site Grabber
              </h2>
              <p className="text-[11px] text-content-muted">
                Crawl a webpage up to 3 levels deep and queue matching files
              </p>
            </div>
          </div>

          <button
            type="button"
            onClick={() => setOpen(false)}
            aria-label="Close Site Grabber"
            className="glass-btn h-8 w-8 p-0 rounded-control text-content-muted hover:text-content-primary"
          >
            <X className="w-4 h-4" />
          </button>
        </div>

        {/* Crawl Configuration Form */}
        <form onSubmit={handleScan} noValidate className="p-4 border-b border-border space-y-3 shrink-0 bg-base/30">
          <div className="flex flex-col sm:flex-row gap-2">
            <div className="flex-1">
              <label htmlFor="grabber-start-url" className="sr-only">
                Start URL
              </label>
              <input
                id="grabber-start-url"
                ref={urlInputRef}
                type="url"
                value={startUrl}
                onChange={(e) => setStartUrl(e.target.value)}
                placeholder="https://example.com/releases/"
                className="w-full h-9 px-3 text-xs glass-input bg-surface border-border text-content-primary placeholder:text-content-muted rounded-control focus:border-accent-primary"
              />
            </div>

            <div className="flex items-center gap-2">
              <label htmlFor="grabber-max-depth" className="text-[11px] font-medium text-content-secondary whitespace-nowrap">
                Depth
              </label>
              <select
                id="grabber-max-depth"
                value={maxDepth}
                onChange={(e) => setMaxDepth(Number(e.target.value))}
                className="h-9 px-2.5 text-xs glass-input bg-surface border-border text-content-primary rounded-control"
              >
                <option value={1}>1 (Page only)</option>
                <option value={2}>2 (Subpages)</option>
                <option value={3}>3 (Deep)</option>
              </select>

              <button
                type="submit"
                disabled={isScanning}
                data-testid="grabber-scan-btn"
                className="gradient-btn h-9 px-4 text-xs font-semibold rounded-control flex items-center gap-1.5 disabled:opacity-60"
              >
                {isScanning ? (
                  <>
                    <Loader2 className="w-3.5 h-3.5 animate-spin" />
                    <span>Scanning…</span>
                  </>
                ) : (
                  <>
                    <Search className="w-3.5 h-3.5" />
                    <span>Scan Site</span>
                  </>
                )}
              </button>
            </div>
          </div>

          {/* Extension Presets */}
          <div className="flex flex-wrap items-center gap-1.5">
            <span className="text-[11px] font-medium text-content-muted mr-1">Filter:</span>
            {PRESET_LABELS.map((p) => (
              <button
                key={p.id}
                type="button"
                onClick={() => setPreset(p.id)}
                className={`px-2.5 py-1 text-[11px] rounded-control border transition-colors ${
                  preset === p.id
                    ? 'border-accent-primary bg-accent-primary/15 text-accent-primary font-semibold'
                    : 'border-border bg-surface text-content-secondary hover:text-content-primary hover:bg-surface-hover'
                }`}
              >
                {p.label}
              </button>
            ))}

            {preset === 'custom' && (
              <input
                type="text"
                aria-label="Custom file extensions"
                value={customExtensions}
                onChange={(e) => setCustomExtensions(e.target.value)}
                placeholder="e.g. iso, tar, xz"
                className="h-7 px-2.5 text-xs glass-input bg-surface border-border text-content-primary placeholder:text-content-muted rounded-control w-40"
              />
            )}
          </div>

          {/* Politeness toggles */}
          <div className="flex flex-wrap items-center gap-4 text-xs text-content-secondary">
            <label className="inline-flex items-center gap-1.5 cursor-pointer select-none">
              <input
                type="checkbox"
                checked={respectRobots}
                onChange={(e) => setRespectRobots(e.target.checked)}
                className="rounded border-border accent-accent-primary"
              />
              <ShieldCheck className="w-3.5 h-3.5 text-status-success" />
              <span>Respect robots.txt</span>
            </label>

            <label className="inline-flex items-center gap-1.5 cursor-pointer select-none">
              <input
                type="checkbox"
                checked={sameDomainOnly}
                onChange={(e) => setSameDomainOnly(e.target.checked)}
                className="rounded border-border accent-accent-primary"
              />
              <span>Same domain only</span>
            </label>
          </div>

          {error && (
            <div
              role="alert"
              className="flex items-center gap-2 px-3 py-2 rounded-control border border-status-error/40 bg-status-error/10 text-status-error text-xs"
            >
              <AlertCircle className="w-4 h-4 shrink-0" />
              <span>{error}</span>
            </div>
          )}
        </form>

        {/* Results toolbar + list */}
        <div className="flex-1 flex flex-col min-h-0 overflow-hidden">
          <div className="flex items-center justify-between gap-2 px-4 py-2.5 border-b border-border bg-surface shrink-0">
            <div className="relative flex-1 max-w-xs">
              <Search className="w-3.5 h-3.5 absolute left-2.5 top-1/2 -translate-y-1/2 text-content-muted pointer-events-none" />
              <input
                type="text"
                aria-label="Filter discovered files"
                value={filterQuery}
                onChange={(e) => setFilterQuery(e.target.value)}
                placeholder="Filter discovered files..."
                className="w-full h-8 pl-8 pr-2.5 text-xs glass-input bg-base/40 border-border text-content-primary placeholder:text-content-muted rounded-control"
              />
            </div>

            <div className="flex items-center gap-2 text-[11px]">
              <span className="font-mono text-content-muted" data-testid="grabber-selected-count">
                {selectedCount} / {results.length} selected
              </span>
              <button
                type="button"
                onClick={selectAllVisible}
                disabled={filteredResults.length === 0}
                className="glass-btn h-7 px-2 text-[11px] rounded-control text-content-secondary hover:text-content-primary disabled:opacity-40"
              >
                Select All
              </button>
              <button
                type="button"
                onClick={selectNoneVisible}
                disabled={filteredResults.length === 0}
                className="glass-btn h-7 px-2 text-[11px] rounded-control text-content-secondary hover:text-content-primary disabled:opacity-40"
              >
                Select None
              </button>
            </div>
          </div>

          <div className="flex-1 overflow-y-auto divide-y divide-border/60">
            {filteredResults.length === 0 ? (
              <div className="py-12 text-center text-xs text-content-muted">
                {isScanning
                  ? 'Scanning page links and downloadable resources…'
                  : hasScanned
                  ? 'No matching files were found for the current filters.'
                  : 'Enter a URL above and click Scan Site to discover downloadable files.'}
              </div>
            ) : (
              filteredResults.map((item) => {
                const checked = selectedUrls.has(item.url);
                const ext = item.file_name.includes('.')
                  ? item.file_name.split('.').pop()?.toUpperCase()
                  : 'FILE';
                return (
                  <label
                    key={item.url}
                    className={`flex items-center gap-3 px-4 py-2.5 cursor-pointer transition-colors focus-within:ring-2 focus-within:ring-inset focus-within:ring-accent-primary ${
                      checked ? 'bg-accent-primary/5' : 'hover:bg-surface-hover/50'
                    }`}
                  >
                    <input
                      type="checkbox"
                      checked={checked}
                      onChange={() => toggleSelect(item.url)}
                      className="sr-only"
                    />
                    {checked ? (
                      <CheckSquare className="w-4 h-4 text-accent-primary shrink-0" />
                    ) : (
                      <Square className="w-4 h-4 text-content-muted shrink-0" />
                    )}
                    <div className="flex-1 min-w-0">
                      <div className="flex items-center gap-2">
                        <span className="text-xs font-medium text-content-primary truncate">
                          {item.file_name}
                        </span>
                        <span className="font-mono text-[10px] px-1.5 py-0.5 rounded bg-surface border border-border text-content-muted shrink-0">
                          {ext}
                        </span>
                        <span className="font-mono text-[10px] text-content-muted shrink-0">
                          D{item.depth}
                        </span>
                      </div>
                      <div className="text-[11px] text-content-muted font-mono truncate">
                        {item.url}
                      </div>
                    </div>
                    {item.size != null && item.size > 0 && (
                      <span className="font-mono text-[11px] text-content-secondary shrink-0">
                        {formatBytes(item.size)}
                      </span>
                    )}
                  </label>
                );
              })
            )}
          </div>
        </div>

        {/* Footer: Destination & Queue + Submit */}
        <div className="p-4 border-t border-border bg-base/40 flex flex-col sm:flex-row items-stretch sm:items-center justify-between gap-3 shrink-0">
          <div className="flex flex-1 flex-wrap items-center gap-2">
            <div className="flex items-center gap-1.5 flex-1 min-w-[180px]">
              <label htmlFor="grabber-save-dir" className="sr-only">
                Destination folder
              </label>
              <input
                id="grabber-save-dir"
                type="text"
                value={saveDir}
                onChange={(e) => setSaveDir(e.target.value)}
                placeholder="Default download folder"
                className="flex-1 h-8 px-2.5 text-xs glass-input bg-surface border-border text-content-primary rounded-control"
              />
              <button
                type="button"
                onClick={handleBrowseDir}
                title="Browse destination folder"
                aria-label="Browse destination folder"
                className="glass-btn h-8 w-8 p-0 rounded-control text-content-secondary hover:text-content-primary"
              >
                <FolderOpen className="w-3.5 h-3.5" />
              </button>
            </div>

            <select
              aria-label="Target queue"
              value={queueId}
              onChange={(e) => setQueueId(e.target.value)}
              className="h-8 px-2.5 text-xs glass-input bg-surface border-border text-content-primary rounded-control"
            >
              {queues.length > 0 ? (
                queues.map((q) => (
                  <option key={q.id} value={q.id}>
                    {q.name}
                  </option>
                ))
              ) : (
                <option value="main">Main Queue</option>
              )}
            </select>
          </div>

          <div className="flex items-center justify-end gap-2">
            <button
              type="button"
              onClick={() => setOpen(false)}
              className="glass-btn h-9 px-3.5 text-xs rounded-control text-content-secondary hover:text-content-primary"
            >
              Cancel
            </button>
            <button
              type="button"
              onClick={handleAddSelected}
              disabled={selectedCount === 0 || isAdding}
              data-testid="grabber-add-selected-btn"
              className="gradient-btn h-9 px-4 text-xs font-semibold rounded-control flex items-center gap-1.5 disabled:opacity-50"
            >
              {isAdding ? (
                <Loader2 className="w-3.5 h-3.5 animate-spin" />
              ) : (
                <Download className="w-3.5 h-3.5" />
              )}
              <span>Add Selected ({selectedCount})</span>
            </button>
          </div>
        </div>
      </div>
    </div>
  );
};
