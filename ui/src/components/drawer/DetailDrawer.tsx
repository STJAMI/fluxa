import React, { useState, useEffect, useRef, useCallback } from 'react';
import {
  X,
  Activity,
  Layers,
  FileCode,
  ShieldCheck,
  Tag,
  FolderOpen,
  Copy,
  Check,
  Star,
  RefreshCw,
  AlertCircle,
  Share2,
} from 'lucide-react';
import { useFluxaStore } from '../../store/useFluxaStore';
import { coreClient } from '../../lib/coreClient';
import {
  formatBytes,
  formatSpeed,
  formatEta,
  formatPercent,
  formatDate,
  formatErrorMessage,
  joinDownloadPath,
} from '../../lib/formatters';
import { ChecksumAlgo, PostDownloadAction } from '../../lib/types.gen';
import { RENAME_TEMPLATE_TOKENS, expandRenameTemplate } from '../../lib/renameTemplate';

export const DetailDrawer: React.FC = () => {
  const closeDrawer = useFluxaStore((s) => s.closeDrawer);
  const item = useFluxaStore(
    useCallback((s) => (s.activeDrawerId ? s.downloads[s.activeDrawerId] : null), [])
  );

  const [activeTab, setActiveTab] = useState<'overview' | 'segments' | 'headers' | 'checksum' | 'meta'>('overview');

  // Copy feedback
  const [copiedUrl, setCopiedUrl] = useState(false);
  const [copiedError, setCopiedError] = useState(false);

  // Speed history for canvas chart (last 30 samples)
  const [speedHistory, setSpeedHistory] = useState<number[]>([]);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  // Throttle canvas redraws to ≤ 2 Hz (500 ms) to avoid re-painting the
  // speed graph on every rAF tick while the drawer is open.
  const lastDrawRef = useRef<number>(0);

  // Checksum computation state
  const [checksumAlgo, setChecksumAlgo] = useState<ChecksumAlgo>('sha256');
  const [expectedHashInput, setExpectedHashInput] = useState<string>('');
  const [computedHash, setComputedHash] = useState<string | null>(null);
  const [checksumMatched, setChecksumMatched] = useState<boolean | null>(null);
  const [checksumError, setChecksumError] = useState<string | null>(null);
  const [copiedHash, setCopiedHash] = useState(false);
  const [computingHash, setComputingHash] = useState(false);
  const activeItemIdRef = useRef<string | null>(item?.id ?? null);
  activeItemIdRef.current = item?.id ?? null;

  // Metadata form state
  const [tags, setTags] = useState<string[]>([]);
  const [tagInput, setTagInput] = useState('');
  const [rating, setRating] = useState(0);
  const [notes, setNotes] = useState('');
  const [metaSaved, setMetaSaved] = useState(false);
  const [postActionType, setPostActionType] = useState<'none' | 'open_file' | 'open_folder' | 'rename_by_template'>('none');
  const [renameTemplate, setRenameTemplate] = useState('{name}_{date}.{ext}');
  const showErrorToast = useFluxaStore((s) => s.showErrorToast);

  const hydratedIdRef = useRef<string | null>(null);
  const drawTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  // Sync form & chart state ONLY when switching to a different download ID
  // (never wipe unsaved notes/tags/post-action edits or speedHistory on download_upserted)
  const itemId = item?.id ?? null;
  useEffect(() => {
    if (!itemId) {
      hydratedIdRef.current = null;
      return;
    }
    if (hydratedIdRef.current === itemId) return;
    const latest = useFluxaStore.getState().downloads[itemId];
    if (!latest) return;
    hydratedIdRef.current = itemId;

    setTags(latest.tags || []);
    setRating(latest.rating || 0);
    setNotes(latest.notes || '');
    setSpeedHistory([latest.speed_bps]);
    setChecksumAlgo(latest.checksum_algo || 'sha256');
    setExpectedHashInput(latest.expected_checksum || '');
    setComputedHash(latest.computed_checksum || null);
    setChecksumMatched(
      latest.computed_checksum && latest.expected_checksum
        ? latest.computed_checksum.trim().toLowerCase() === latest.expected_checksum.trim().toLowerCase()
        : null
    );
    setChecksumError(null);
    setComputingHash(false);
    const pa = latest.post_action || { type: 'none' };
    if (pa.type === 'rename_by_template') {
      setPostActionType('rename_by_template');
      setRenameTemplate(pa.value || '{name}_{date}.{ext}');
    } else if (pa.type === 'open_file' || pa.type === 'open_folder') {
      setPostActionType(pa.type);
    } else {
      setPostActionType('none');
    }
  }, [itemId]);

  const handleSavePostAction = async (newType?: string, newTemplate?: string) => {
    if (!item) return;
    const typeToUse = newType || postActionType;
    const templateToUse = newTemplate !== undefined ? newTemplate : renameTemplate;
    const post_action: PostDownloadAction =
      typeToUse === 'open_file'
        ? { type: 'open_file' }
        : typeToUse === 'open_folder'
        ? { type: 'open_folder' }
        : typeToUse === 'rename_by_template'
        ? { type: 'rename_by_template', value: templateToUse.trim() || '{name}.{ext}' }
        : { type: 'none' };

    try {
      await coreClient.dispatch('update_download_meta', {
        id: item.id,
        tags,
        rating,
        notes,
        post_action,
      });
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      showErrorToast(formatErrorMessage(msg) || msg, 'Save Failed');
    }
  };

  // Update speed history buffer
  useEffect(() => {
    if (!item) return;
    setSpeedHistory((prev) => {
      const next = [...prev, item.speed_bps];
      return next.slice(-30);
    });
  }, [item?.id, item?.speed_bps]);

  // Draw real-time canvas speed graph — throttled to 2 Hz with trailing paint.
  useEffect(() => {
    if (activeTab !== 'overview' || !canvasRef.current || speedHistory.length === 0) return;

    const paint = () => {
      lastDrawRef.current = performance.now();
      const canvas = canvasRef.current;
      if (!canvas) return;
      const ctx = canvas.getContext('2d');
      if (!ctx) return;

      const width = canvas.width;
      const height = canvas.height;
      ctx.clearRect(0, 0, width, height);

      const maxSpeed = Math.max(...speedHistory, 1_000_000) * 1.15; // 15% visual headroom above peak
      const isLight =
        typeof document !== 'undefined' && document.documentElement.dataset.theme === 'light';

      // Theme-aware background grid lines
      ctx.strokeStyle = isLight ? 'rgba(15, 23, 42, 0.08)' : 'rgba(255, 255, 255, 0.06)';
      ctx.lineWidth = 1;
      for (let y = 0; y < height; y += height / 4) {
        ctx.beginPath();
        ctx.moveTo(0, y);
        ctx.lineTo(width, y);
        ctx.stroke();
      }

      if (speedHistory.length < 2) {
        // Draw single baseline point / horizontal reference without bogus triangle area fill
        const y = height - (speedHistory[0] / maxSpeed) * (height - 10) - 5;
        ctx.beginPath();
        ctx.moveTo(0, y);
        ctx.lineTo(width, y);
        ctx.strokeStyle = '#7C5CFF';
        ctx.lineWidth = 2;
        ctx.stroke();
        return;
      }

      // Speed curve
      ctx.beginPath();
      const step = width / (speedHistory.length - 1);
      speedHistory.forEach((speed, i) => {
        const x = i * step;
        const y = height - (speed / maxSpeed) * (height - 10) - 5;
        if (i === 0) ctx.moveTo(x, y);
        else ctx.lineTo(x, y);
      });

      // Stroke curve
      ctx.strokeStyle = '#7C5CFF';
      ctx.lineWidth = 2;
      ctx.stroke();

      // Area fill
      ctx.lineTo(width, height);
      ctx.lineTo(0, height);
      ctx.closePath();
      const gradient = ctx.createLinearGradient(0, 0, 0, height);
      gradient.addColorStop(0, isLight ? 'rgba(99, 102, 241, 0.25)' : 'rgba(124, 92, 255, 0.35)');
      gradient.addColorStop(1, 'rgba(34, 211, 238, 0.0)');
      ctx.fillStyle = gradient;
      ctx.fill();
    };

    const elapsed = performance.now() - lastDrawRef.current;
    if (elapsed >= 500 || lastDrawRef.current === 0) {
      paint();
    } else {
      if (drawTimerRef.current !== null) clearTimeout(drawTimerRef.current);
      drawTimerRef.current = setTimeout(() => {
        drawTimerRef.current = null;
        paint();
      }, 500 - elapsed);
    }

    return () => {
      if (drawTimerRef.current !== null) {
        clearTimeout(drawTimerRef.current);
        drawTimerRef.current = null;
      }
    };
  }, [activeTab, speedHistory]);

  if (!item) return null;

  const isSizeUnknown = item.size === undefined || item.size === null || item.size <= 0;
  const percent = item.status === 'completed' ? 100 : formatPercent(item.downloaded, item.size);

  const handleCopyUrl = async () => {
    try {
      await navigator.clipboard.writeText(item.url);
      setCopiedUrl(true);
      setTimeout(() => setCopiedUrl(false), 1500);
    } catch {
      showErrorToast('Clipboard access was denied.', 'Copy Failed');
    }
  };

  const handleCopyError = async () => {
    if (!item?.error) return;
    try {
      await navigator.clipboard.writeText(item.error);
      setCopiedError(true);
      setTimeout(() => setCopiedError(false), 1500);
    } catch {
      showErrorToast('Clipboard access was denied.', 'Copy Failed');
    }
  };

  const handleRevealFolder = async () => {
    const fullPath = joinDownloadPath(item.dir, item.file_name);
    await coreClient.revealInFolder(fullPath, item.id);
  };

  const handleComputeChecksum = async () => {
    const requestItemId = item.id;
    setComputingHash(true);
    setChecksumError(null);
    try {
      const trimmedExpected = expectedHashInput.trim();
      const res = await coreClient.dispatch('verify_checksum', {
        id: requestItemId,
        algo: checksumAlgo,
        expected: trimmedExpected || null,
      });
      if (activeItemIdRef.current !== requestItemId) return;
      setComputedHash(res.actual);
      setChecksumMatched(res.matched ?? null);
    } catch (err) {
      if (activeItemIdRef.current !== requestItemId) return;
      console.error('[DetailDrawer] Checksum error:', err);
      setChecksumError(err instanceof Error ? err.message : String(err));
    } finally {
      if (activeItemIdRef.current === requestItemId) {
        setComputingHash(false);
      }
    }
  };

  const handleCopyHash = async () => {
    if (!computedHash) return;
    try {
      await navigator.clipboard.writeText(computedHash);
      setCopiedHash(true);
      setTimeout(() => setCopiedHash(false), 1500);
    } catch {
      // ignore clipboard errors in restricted contexts
    }
  };

  const handleSaveMeta = async () => {
    const post_action: PostDownloadAction =
      postActionType === 'open_file'
        ? { type: 'open_file' }
        : postActionType === 'open_folder'
        ? { type: 'open_folder' }
        : postActionType === 'rename_by_template'
        ? { type: 'rename_by_template', value: renameTemplate.trim() || '{name}.{ext}' }
        : { type: 'none' };

    await coreClient.dispatch('update_download_meta', {
      id: item.id,
      tags,
      rating,
      notes,
      post_action,
    });
    setMetaSaved(true);
    setTimeout(() => setMetaSaved(false), 1500);
  };

  const handleAddTag = (e: React.KeyboardEvent) => {
    if ((e.key === 'Enter' || e.key === ',') && tagInput.trim()) {
      e.preventDefault();
      const newTag = tagInput.trim().replace(/^,|,$/g, '');
      if (newTag && !tags.includes(newTag)) {
        setTags([...tags, newTag]);
      }
      setTagInput('');
    }
  };

  const handleRemoveTag = (tagToRemove: string) => {
    setTags(tags.filter((t) => t !== tagToRemove));
  };

  if (!item) {
    return null;
  }

  return (
    <aside
      data-testid="detail-drawer"
      aria-label="Download details"
      className="w-96 max-w-full border-l border-border bg-surface backdrop-blur-glass flex flex-col h-full shrink-0 select-none z-20 max-xl:absolute max-xl:right-0 max-xl:top-0 max-xl:bottom-0 max-xl:z-30 max-xl:shadow-2xl animate-in slide-in-from-right-4 duration-200"
    >
      {/* Drawer Header */}
      <div className="h-14 border-b border-border bg-surface px-4 flex items-center justify-between select-none shrink-0">
        <div className="flex flex-col truncate pr-2">
          <span className="font-semibold text-xs text-content-primary truncate" title={item.file_name}>
            {item.file_name}
          </span>
          <span className="text-[10px] text-content-muted font-mono truncate">
            {isSizeUnknown && item.status !== 'completed' ? 'Size unknown' : formatBytes(item.size)} |{' '}
            {item.error?.includes('missing') || item.error?.includes('not found') ? (
              <span data-testid="drawer-status-badge" className="text-status-error font-semibold">FILE MISSING</span>
            ) : (
              item.status.toUpperCase()
            )}
          </span>
        </div>

        <button
          type="button"
          data-testid="close-drawer-button"
          aria-label="Close details"
          onClick={closeDrawer}
          className="glass-btn h-8 w-8 p-0 rounded-control text-content-muted hover:text-content-primary shrink-0"
          title="Close details"
        >
          <X className="w-4 h-4" />
        </button>
      </div>

      {/* Drawer Tabs */}
      <div
        role="tablist"
        aria-label="Download detail sections"
        data-testid="detail-drawer-tabs"
        className="grid grid-cols-5 border-b border-border bg-surface/50 text-[10.5px] shrink-0 px-1 pt-1 gap-0.5"
      >
        <button
          type="button"
          role="tab"
          aria-selected={activeTab === 'overview'}
          data-testid="tab-overview"
          onClick={() => setActiveTab('overview')}
          title="Overview"
          className={`px-0.5 py-1.5 rounded-t-control border-b-2 font-medium transition-colors min-w-0 ${
            activeTab === 'overview'
              ? 'border-accent-primary text-accent-primary bg-surface'
              : 'border-transparent text-content-muted hover:text-content-primary'
          }`}
        >
          <div className="flex flex-col items-center justify-center gap-0.5 min-w-0">
            <Activity className="w-3.5 h-3.5 shrink-0" />
            <span className="leading-none">Overview</span>
          </div>
        </button>

        <button
          type="button"
          role="tab"
          aria-selected={activeTab === 'segments'}
          data-testid="tab-segments"
          onClick={() => setActiveTab('segments')}
          title="Segments"
          className={`px-0.5 py-1.5 rounded-t-control border-b-2 font-medium transition-colors min-w-0 ${
            activeTab === 'segments'
              ? 'border-accent-primary text-accent-primary bg-surface'
              : 'border-transparent text-content-muted hover:text-content-primary'
          }`}
        >
          <div className="flex flex-col items-center justify-center gap-0.5 min-w-0">
            <Layers className="w-3.5 h-3.5 shrink-0" />
            <span className="leading-none">Segments</span>
          </div>
        </button>

        <button
          type="button"
          role="tab"
          aria-selected={activeTab === 'headers'}
          data-testid="tab-headers"
          onClick={() => setActiveTab('headers')}
          title="Headers"
          className={`px-0.5 py-1.5 rounded-t-control border-b-2 font-medium transition-colors min-w-0 ${
            activeTab === 'headers'
              ? 'border-accent-primary text-accent-primary bg-surface'
              : 'border-transparent text-content-muted hover:text-content-primary'
          }`}
        >
          <div className="flex flex-col items-center justify-center gap-0.5 min-w-0">
            <FileCode className="w-3.5 h-3.5 shrink-0" />
            <span className="leading-none">Headers</span>
          </div>
        </button>

        <button
          type="button"
          role="tab"
          aria-selected={activeTab === 'checksum'}
          data-testid="tab-checksum"
          aria-label="Checksum Verify"
          onClick={() => setActiveTab('checksum')}
          title="Checksum Verify"
          className={`px-0.5 py-1.5 rounded-t-control border-b-2 font-medium transition-colors min-w-0 ${
            activeTab === 'checksum'
              ? 'border-accent-primary text-accent-primary bg-surface'
              : 'border-transparent text-content-muted hover:text-content-primary'
          }`}
        >
          <div className="flex flex-col items-center justify-center gap-0.5 min-w-0">
            <ShieldCheck className="w-3.5 h-3.5 shrink-0" />
            <span className="leading-none">Checksum</span>
          </div>
        </button>

        <button
          type="button"
          role="tab"
          aria-selected={activeTab === 'meta'}
          data-testid="tab-meta"
          aria-label="Info Notes"
          onClick={() => setActiveTab('meta')}
          title="Info & Notes"
          className={`px-0.5 py-1.5 rounded-t-control border-b-2 font-medium transition-colors min-w-0 ${
            activeTab === 'meta'
              ? 'border-accent-primary text-accent-primary bg-surface'
              : 'border-transparent text-content-muted hover:text-content-primary'
          }`}
        >
          <div className="flex flex-col items-center justify-center gap-0.5 min-w-0">
            <Tag className="w-3.5 h-3.5 shrink-0" />
            <span className="leading-none">Info</span>
          </div>
        </button>
      </div>

      {/* Tab Contents */}
      <div role="tabpanel" className="flex-1 overflow-y-auto p-4 text-xs space-y-4">
        {/* Tab 1: Overview */}
        {activeTab === 'overview' && (
          <div className="space-y-4">
            {/* Error Details Card */}
            {item.error && (
              <div
                data-testid="detail-drawer-error"
                className="glass-card p-3 border-status-error/40 bg-status-error/10 space-y-2 rounded-control"
              >
                <div className="flex items-center justify-between">
                  <div className="flex items-center gap-1.5 text-status-error font-semibold text-xs">
                    <AlertCircle className="w-4 h-4 shrink-0" />
                    <span>{formatErrorMessage(item.error)}</span>
                  </div>
                  <button
                    onClick={handleCopyError}
                    className="glass-btn-sm h-6 px-2 text-[10px] gap-1 flex items-center rounded-control text-content-muted hover:text-content-primary"
                    title="Copy full error message"
                  >
                    {copiedError ? (
                      <>
                        <Check className="w-3 h-3 text-status-success" />
                        <span>Copied</span>
                      </>
                    ) : (
                      <>
                        <Copy className="w-3 h-3" />
                        <span>Copy</span>
                      </>
                    )}
                  </button>
                </div>
                <div>
                  <span className="text-[10px] text-content-muted uppercase tracking-wider font-semibold block mb-1">
                    Full Diagnostic Details
                  </span>
                  <pre
                    data-testid="detail-drawer-error-full"
                    className="font-mono text-[10px] leading-relaxed text-content-primary bg-base/80 p-2.5 rounded-control border border-border whitespace-pre-wrap break-all select-text max-h-48 overflow-y-auto"
                  >
                    {item.error}
                  </pre>
                </div>
              </div>
            )}

            {/* Live Speed Graph */}
            <div className="glass-card p-3 flex flex-col gap-2">
              <div className="flex items-center justify-between">
                <span className="text-[11px] font-semibold text-content-muted uppercase tracking-wider">
                  Live Throughput
                </span>
                <span className="font-mono text-xs font-bold text-accent-secondary tabular-nums">
                  {formatSpeed(item.speed_bps)}
                </span>
              </div>
              <div className="h-28 w-full bg-base/60 rounded-control overflow-hidden border border-border">
                <canvas ref={canvasRef} width={340} height={112} className="w-full h-full" />
              </div>
            </div>

            {/* Progress summary */}
            <div className="glass-card p-3 space-y-2">
              <div className="flex items-center justify-between text-xs">
                <span className="font-medium text-content-primary">Overall Progress</span>
                <span className="font-mono font-bold text-accent-primary tabular-nums">
                  {isSizeUnknown && item.status !== 'completed' ? '—' : `${percent}%`}
                </span>
              </div>
              <div className="relative w-full h-2 bg-surface rounded-full overflow-hidden border border-border">
                <div
                  className="h-full bg-gradient-progress transition-all duration-200"
                  style={{ width: `${percent}%` }}
                />
              </div>
              <div className="grid grid-cols-2 gap-2 text-[11px] pt-1 text-content-muted">
                <div>Downloaded: <span className="font-mono text-content-primary">{formatBytes(item.downloaded)}</span></div>
                <div>
                  Total Size:{' '}
                  <span className="font-mono text-content-primary">
                    {isSizeUnknown && item.status !== 'completed' ? 'Unknown' : formatBytes(item.size)}
                  </span>
                </div>
                <div>
                  Remaining:{' '}
                  <span className="font-mono text-content-primary">
                    {isSizeUnknown && item.status !== 'completed'
                      ? '—'
                      : formatBytes(Math.max(0, (item.size || 0) - item.downloaded))}
                  </span>
                </div>
                <div>ETA: <span className="font-mono text-content-primary">{formatEta(item.eta_secs)}</span></div>
              </div>
            </div>

            {/* BitTorrent Swarm Stats */}
            {(item.kind === 'torrent' || item.kind === 'magnet') && (
              <div
                data-testid="detail-torrent-stats"
                className="glass-card p-3 space-y-2 border-cyan-500/30 bg-cyan-500/5 rounded-control"
              >
                <div className="flex items-center justify-between">
                  <span className="text-[11px] font-semibold text-cyan-400 uppercase tracking-wider flex items-center gap-1.5">
                    <Share2 className="w-3.5 h-3.5" />
                    BitTorrent Swarm Stats
                  </span>
                  <span className="px-1.5 py-0.5 rounded text-[10px] font-mono bg-cyan-500/20 text-cyan-300">
                    librqbit
                  </span>
                </div>
                <div className="grid grid-cols-2 gap-2 text-[11px] pt-1 text-content-muted">
                  <div>
                    Connected Peers:{' '}
                    <span className="font-mono text-content-primary font-semibold">
                      {item.peers ?? 0}
                    </span>
                  </div>
                  <div>
                    Upload Speed:{' '}
                    <span className="font-mono text-content-primary">
                      {formatSpeed(item.upload_speed_bps || 0)}
                    </span>
                  </div>
                </div>
              </div>
            )}

            {/* Properties List */}
            <div className="glass-card p-3 space-y-2.5 text-[11px]">
              <div>
                <span className="text-content-muted block mb-0.5">Source URL</span>
                <div className="flex items-center gap-1.5 font-mono text-[10px] text-content-secondary bg-surface p-1.5 rounded-control border border-border break-all">
                  <span className="flex-1 truncate select-text">{item.url}</span>
                  <button
                    type="button"
                    aria-label="Copy source URL"
                    title="Copy source URL"
                    onClick={handleCopyUrl}
                    className="text-content-muted hover:text-content-primary shrink-0"
                  >
                    {copiedUrl ? <Check className="w-3.5 h-3.5 text-status-success" /> : <Copy className="w-3.5 h-3.5" />}
                  </button>
                </div>
              </div>

              <div>
                <span className="text-content-muted block mb-0.5">Destination Directory</span>
                <div className="flex items-center justify-between bg-surface p-1.5 rounded-control border border-border">
                  <span className="truncate text-content-primary font-mono text-[10px] select-text">{item.dir}</span>
                  <button
                    type="button"
                    data-testid="drawer-open-folder-btn"
                    aria-label="Open containing folder"
                    onClick={handleRevealFolder}
                    className="text-content-muted hover:text-accent-primary ml-1 shrink-0"
                    title="Open Folder"
                  >
                    <FolderOpen className="w-3.5 h-3.5" />
                  </button>
                </div>
              </div>

              <div className="grid grid-cols-2 gap-2 pt-1 border-t border-border">
                <div>Created: <span className="text-content-primary">{formatDate(item.created_at)}</span></div>
                <div>Mode: <span className="text-content-primary uppercase font-mono">{item.mode}</span></div>
              </div>
            </div>

            {/* After Download / Post-Action */}
            <div className="glass-card p-3 space-y-2.5">
              <div className="flex items-center justify-between">
                <span className="text-[11px] font-semibold text-content-muted uppercase tracking-wider">
                  After Download / Post-Action
                </span>
                {metaSaved && (
                  <span className="text-[10px] text-status-success flex items-center gap-1 font-medium">
                    <Check className="w-3 h-3" /> Saved
                  </span>
                )}
              </div>

              <div>
                <label htmlFor="drawer-post-action-select" className="block text-[11px] text-content-muted mb-1">
                  Action on completion
                </label>
                <select
                  id="drawer-post-action-select"
                  data-testid="drawer-post-action-select"
                  value={postActionType}
                  onChange={(e) => {
                    const val = e.target.value as typeof postActionType;
                    setPostActionType(val);
                    handleSavePostAction(val);
                  }}
                  className="w-full glass-input text-xs bg-surface text-content-primary"
                >
                  <option value="none" className="bg-base text-content-primary">None</option>
                  <option value="open_file" className="bg-base text-content-primary">Open File</option>
                  <option value="open_folder" className="bg-base text-content-primary">Open Folder</option>
                  <option value="rename_by_template" className="bg-base text-content-primary">Rename by template</option>
                </select>
              </div>

              {postActionType === 'rename_by_template' && (
                <div data-testid="drawer-rename-template-container" className="p-2.5 rounded-control bg-surface border border-border space-y-2">
                  <div className="flex items-center justify-between">
                    <label htmlFor="drawer-rename-template-input" className="text-[11px] font-semibold text-content-primary">
                      Rename Template
                    </label>
                    <span className="text-[10px] text-content-muted">Click token to append</span>
                  </div>
                  <div className="flex gap-1.5">
                    <input
                      id="drawer-rename-template-input"
                      data-testid="drawer-rename-template-input"
                      type="text"
                      value={renameTemplate}
                      onChange={(e) => setRenameTemplate(e.target.value)}
                      onBlur={() => handleSavePostAction('rename_by_template', renameTemplate)}
                      onKeyDown={(e) => {
                        if (e.key === 'Enter') {
                          handleSavePostAction('rename_by_template', renameTemplate);
                        }
                      }}
                      placeholder="{name}_{date}.{ext}"
                      className="flex-1 glass-input text-xs font-mono"
                    />
                    <button
                      type="button"
                      data-testid="drawer-save-template-btn"
                      onClick={() => handleSavePostAction('rename_by_template', renameTemplate)}
                      className="px-2.5 py-1 rounded bg-accent-primary text-white font-medium text-[11px] hover:bg-accent-primary/90"
                    >
                      Apply
                    </button>
                  </div>

                  {/* Token chips */}
                  <div className="flex flex-wrap gap-1">
                    {RENAME_TEMPLATE_TOKENS.map((t) => (
                      <button
                        key={t.token}
                        type="button"
                        title={t.description}
                        onClick={() => {
                          const next = renameTemplate + t.token;
                          setRenameTemplate(next);
                          handleSavePostAction('rename_by_template', next);
                        }}
                        className="px-1.5 py-0.5 rounded bg-surface-hover hover:bg-accent-primary/20 hover:text-accent-primary border border-border text-[10px] font-mono text-content-secondary transition-colors"
                      >
                        {t.token}
                      </button>
                    ))}
                  </div>

                  {/* Live Preview */}
                  <div className="p-2 rounded bg-surface-active/50 border border-border/80 flex items-center justify-between text-[11px]">
                    <span className="text-content-muted">Live Preview:</span>
                    <span data-testid="drawer-rename-template-preview" className="font-mono font-medium text-accent-primary truncate max-w-[200px]">
                      {expandRenameTemplate(renameTemplate, item.file_name, item.url, item.category_id || 'other')}
                    </span>
                  </div>
                </div>
              )}
            </div>
          </div>
        )}

        {/* Tab 2: Segments */}
        {activeTab === 'segments' && (
          <div className="space-y-3">
            <div className="text-xs text-content-muted flex items-center justify-between">
              <span>{item.segments.length} Connection Segments</span>
              <span className="font-mono text-[11px] text-accent-primary">{item.max_connections} max connections</span>
            </div>

            {item.segments.length === 0 ? (
              <div className="glass-card p-4 text-center text-content-muted text-xs">
                No active segment breakdown available.
              </div>
            ) : (
              <div className="space-y-1.5">
                {item.segments.map((seg) => {
                  const segLen = seg.end - seg.start + 1;
                  const segPct = segLen > 0 ? Math.round((seg.downloaded / segLen) * 100) : 0;
                  return (
                    <div key={seg.idx} className="glass-card p-2.5 flex flex-col gap-1.5 text-xs">
                      <div className="flex items-center justify-between">
                        <div className="flex items-center gap-1.5 font-medium">
                          <span className={`w-2 h-2 rounded-full ${seg.active ? 'bg-status-success animate-pulse' : 'bg-content-muted'}`} />
                          <span>Part #{seg.idx + 1}</span>
                        </div>
                        <span className="font-mono text-[11px] text-accent-secondary tabular-nums">
                          {formatSpeed(seg.speed_bps)}
                        </span>
                      </div>

                      <div className="w-full h-1.5 bg-surface rounded-full overflow-hidden border border-border">
                        <div
                          className={`h-full transition-all duration-150 ${seg.active ? 'bg-gradient-accent' : 'bg-accent-primary/50'}`}
                          style={{ width: `${segPct}%` }}
                        />
                      </div>

                      <div className="flex items-center justify-between text-[10px] font-mono text-content-muted">
                        <span>Range: {formatBytes(seg.start)} - {formatBytes(seg.end)}</span>
                        <span>{segPct}%</span>
                      </div>
                    </div>
                  );
                })}
              </div>
            )}
          </div>
        )}

        {/* Tab 3: Headers & Mirrors */}
        {activeTab === 'headers' && (
          <div className="space-y-3">
            <div className="glass-card p-3 space-y-2">
              <span className="text-[11px] font-semibold text-content-muted uppercase tracking-wider block">
                Server Response Headers
              </span>
              <div className="space-y-1.5 font-mono text-[11px] select-text">
                {!item.etag && !item.last_modified && Object.keys(item.headers).length === 0 && (
                  <p className="font-sans text-[11px] text-content-muted">
                    No server response headers recorded yet.
                  </p>
                )}
                {item.etag && (
                  <div className="flex justify-between border-b border-border/50 pb-1">
                    <span className="text-content-muted">ETag</span>
                    <span className="text-content-primary truncate max-w-[180px]">{item.etag}</span>
                  </div>
                )}
                {item.last_modified && (
                  <div className="flex justify-between border-b border-border/50 pb-1">
                    <span className="text-content-muted">Last-Modified</span>
                    <span className="text-content-primary">{item.last_modified}</span>
                  </div>
                )}
                {Object.entries(item.headers).map(([k, v]) => (
                  <div key={k} className="flex justify-between border-b border-border/50 pb-1">
                    <span className="text-content-muted truncate mr-2">{k}</span>
                    <span className="text-content-primary truncate max-w-[180px]">{v}</span>
                  </div>
                ))}
              </div>
            </div>

            {/* Mirrors */}
            <div className="glass-card p-3 space-y-2">
              <span className="text-[11px] font-semibold text-content-muted uppercase tracking-wider block">
                Mirrors ({item.mirrors.length})
              </span>
              {item.mirrors.length === 0 ? (
                <p className="text-[11px] text-content-muted">No mirror URLs configured for this file.</p>
              ) : (
                <div className="space-y-1 font-mono text-[10px] text-content-secondary select-text">
                  {item.mirrors.map((m, i) => (
                    <div key={i} className="p-1.5 rounded-control bg-surface border border-border truncate">
                      {m}
                    </div>
                  ))}
                </div>
              )}
            </div>
          </div>
        )}

        {/* Tab 4: Checksum Verifier */}
        {activeTab === 'checksum' && (
          <div className="glass-card p-3 space-y-3">
            <span className="text-[11px] font-semibold text-content-muted uppercase tracking-wider block">
              Cryptographic Integrity
            </span>

            <div>
              <label htmlFor="drawer-checksum-algo" className="block text-[11px] text-content-muted mb-1">
                Algorithm
              </label>
              <select
                id="drawer-checksum-algo"
                data-testid="checksum-algo-select"
                value={checksumAlgo}
                onChange={(e) => setChecksumAlgo(e.target.value as ChecksumAlgo)}
                className="w-full glass-input text-xs bg-surface text-content-primary"
              >
                <option value="sha256" className="bg-base text-content-primary">SHA-256 (Default)</option>
                <option value="sha1" className="bg-base text-content-primary">SHA-1</option>
                <option value="md5" className="bg-base text-content-primary">MD5</option>
                <option value="sha512" className="bg-base text-content-primary">SHA-512</option>
              </select>
            </div>

            <div>
              <label htmlFor="drawer-expected-checksum" className="block text-[11px] text-content-muted mb-1">
                Expected Hash (Optional)
              </label>
              <input
                id="drawer-expected-checksum"
                data-testid="checksum-expected-input"
                type="text"
                value={expectedHashInput}
                onChange={(e) => {
                  const val = e.target.value;
                  setExpectedHashInput(val);
                  if (computedHash && val.trim()) {
                    setChecksumMatched(computedHash.trim().toLowerCase() === val.trim().toLowerCase());
                  } else {
                    setChecksumMatched(null);
                  }
                }}
                placeholder="Paste expected hex digest to verify..."
                className="w-full glass-input text-[11px] font-mono bg-surface text-content-primary placeholder:text-content-muted"
              />
            </div>

            {checksumError && (
              <div
                role="alert"
                className="p-2 rounded-control border border-status-error/40 bg-status-error/10 text-status-error text-[11px]"
              >
                {checksumError}
              </div>
            )}

            {computedHash && (
              <div>
                <div className="flex items-center justify-between mb-1">
                  <label className="text-[11px] text-content-muted">Computed Hash</label>
                  <button
                    type="button"
                    onClick={handleCopyHash}
                    data-testid="checksum-copy-btn"
                    className="text-[10px] text-content-secondary hover:text-content-primary inline-flex items-center gap-1"
                  >
                    {copiedHash ? (
                      <>
                        <Check className="w-3 h-3 text-status-success" />
                        <span>Copied</span>
                      </>
                    ) : (
                      <>
                        <Copy className="w-3 h-3" />
                        <span>Copy</span>
                      </>
                    )}
                  </button>
                </div>
                <div
                  data-testid="checksum-actual-value"
                  className="p-2 rounded-control bg-surface border border-border font-mono text-[10px] break-all text-accent-secondary select-text"
                >
                  {computedHash}
                </div>

                {checksumMatched === true && (
                  <div
                    data-testid="checksum-match-badge"
                    className="mt-2 inline-flex items-center gap-1.5 px-2.5 py-1 rounded-control bg-status-success/15 border border-status-success/40 text-status-success text-xs font-semibold"
                  >
                    <Check className="w-3.5 h-3.5" />
                    <span>Match — Integrity Verified</span>
                  </div>
                )}

                {checksumMatched === false && (
                  <div
                    data-testid="checksum-mismatch-badge"
                    className="mt-2 inline-flex items-center gap-1.5 px-2.5 py-1 rounded-control bg-status-error/15 border border-status-error/40 text-status-error text-xs font-semibold"
                  >
                    <X className="w-3.5 h-3.5" />
                    <span>Mismatch — File May Be Corrupted</span>
                  </div>
                )}
              </div>
            )}

            <button
              type="button"
              data-testid="checksum-verify-btn"
              onClick={handleComputeChecksum}
              disabled={computingHash}
              className="gradient-btn w-full h-8 text-xs font-semibold rounded-control flex items-center justify-center"
            >
              <RefreshCw className={`w-3.5 h-3.5 mr-1.5 ${computingHash ? 'animate-spin' : ''}`} />
              <span>{computingHash ? 'Verifying Checksum...' : 'Compute / Verify'}</span>
            </button>
          </div>
        )}

        {/* Tab 5: Properties & Notes */}
        {activeTab === 'meta' && (
          <div className="glass-card p-3 space-y-3.5">
            <span className="text-[11px] font-semibold text-content-muted uppercase tracking-wider block">
              Organization & Notes
            </span>

            {/* Rating */}
            <div>
              <label className="block text-[11px] text-content-muted mb-1">Rating</label>
              <div className="flex items-center gap-1">
                {[1, 2, 3, 4, 5].map((star) => (
                  <button
                    key={star}
                    type="button"
                    aria-label={`Rate ${star} ${star === 1 ? 'star' : 'stars'}`}
                    onClick={() => setRating(star === rating ? 0 : star)}
                    className="p-1 text-content-muted hover:text-amber-400 transition-colors"
                  >
                    <Star
                      className={`w-4 h-4 ${star <= rating ? 'fill-amber-400 text-amber-400' : 'text-content-muted'}`}
                    />
                  </button>
                ))}
              </div>
            </div>

            {/* Tags */}
            <div>
              <label className="block text-[11px] text-content-muted mb-1">Tags (press Enter or comma)</label>
              <div className="flex flex-wrap gap-1.5 mb-1.5">
                {tags.map((t) => (
                  <span
                    key={t}
                    className="inline-flex items-center gap-1 px-2 py-0.5 rounded-full bg-accent-primary/15 text-accent-primary text-[10px] font-medium border border-accent-primary/20"
                  >
                    <span>{t}</span>
                    <button
                      type="button"
                      aria-label={`Remove tag ${t}`}
                      onClick={() => handleRemoveTag(t)}
                      className="hover:text-status-error"
                    >
                      <X className="w-3 h-3" />
                    </button>
                  </span>
                ))}
              </div>
              <input
                type="text"
                value={tagInput}
                onChange={(e) => setTagInput(e.target.value)}
                onKeyDown={handleAddTag}
                placeholder="Add tag..."
                className="w-full glass-input text-xs"
              />
            </div>

            {/* Notes */}
            <div>
              <label className="block text-[11px] text-content-muted mb-1">Notes</label>
              <textarea
                rows={4}
                value={notes}
                onChange={(e) => setNotes(e.target.value)}
                placeholder="Personal notes about this download..."
                className="w-full glass-input text-xs resize-none"
              />
            </div>

            <button
              onClick={handleSaveMeta}
              className="gradient-btn w-full h-8 text-xs font-semibold rounded-control"
            >
              <span>{metaSaved ? 'Saved!' : 'Save Properties'}</span>
            </button>
          </div>
        )}
      </div>
    </aside>
  );
};
