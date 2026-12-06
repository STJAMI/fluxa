import React, { useState, useEffect, useRef } from 'react';
import {
  X,
  Search,
  FolderOpen,
  CheckCircle2,
  AlertCircle,
  Layers,
  Sparkles,
  Link as LinkIcon,
  ListPlus,
  FileUp,
} from 'lucide-react';
import { useFluxaStore } from '../../store/useFluxaStore';
import { coreClient } from '../../lib/coreClient';
import {
  ProbeResult,
  AddDownloadRequest,
  StartMode,
  ChecksumAlgo,
  PostDownloadAction,
  MediaProbeResult,
} from '../../lib/types.gen';
import { formatBytes } from '../../lib/formatters';
import { RENAME_TEMPLATE_TOKENS, expandRenameTemplate } from '../../lib/renameTemplate';

export function isVideoDomainOrYtdlp(url: string, mediaType?: string | null): boolean {
  if (mediaType === 'ytdlp') return true;
  try {
    const u = new URL(url);
    const h = u.hostname.toLowerCase();
    return (
      h.includes('youtube.com') ||
      h.includes('youtu.be') ||
      h.includes('vimeo.com') ||
      h.includes('twitch.tv') ||
      h.includes('tiktok.com') ||
      h.includes('twitter.com') ||
      h.includes('x.com') ||
      h.includes('dailymotion.com')
    );
  } catch {
    return false;
  }
}

const MAX_TORRENT_FILE_BYTES = 10 * 1024 * 1024; // 10 MiB safety cap

function formatDuration(secs?: number | null): string {
  if (!secs || !Number.isFinite(secs) || secs <= 0) return '';
  const total = Math.floor(secs);
  const m = Math.floor(total / 60);
  const s = total % 60;
  if (m < 60) {
    return `${m}:${s.toString().padStart(2, '0')}`;
  }
  const h = Math.floor(m / 60);
  const remM = m % 60;
  return `${h}:${remM.toString().padStart(2, '0')}:${s.toString().padStart(2, '0')}`;
}

function isSupportedDownloadUrl(raw: string): boolean {
  const lower = raw.trim().toLowerCase();
  return (
    lower.startsWith('http://') ||
    lower.startsWith('https://') ||
    lower.startsWith('ftp://') ||
    lower.startsWith('magnet:')
  );
}

function resolveCategoryId(categories: { id: string }[], canonicalId: string): string {
  const bare = canonicalId.replace(/^cat-/, '');
  const matched = categories.find((c) => c.id === bare || c.id === `cat-${bare}`);
  return matched ? matched.id : bare;
}

export const AddDownloadDialog: React.FC = () => {
  const addDialogOpen = useFluxaStore((s) => s.addDialogOpen);
  const setAddDialogOpen = useFluxaStore((s) => s.setAddDialogOpen);
  const clearPendingCaptureRequest = useFluxaStore((s) => s.clearPendingCaptureRequest);
  const categories = useFluxaStore((s) => s.categories);
  const queues = useFluxaStore((s) => s.queues);
  const settings = useFluxaStore((s) => s.settings);

  const [tab, setTab] = useState<'single' | 'batch'>('single');

  // Single URL state
  const [url, setUrl] = useState('');
  const [fileName, setFileName] = useState('');
  const [destinationDir, setDestinationDir] = useState(settings.default_download_dir);
  const [categoryId, setCategoryId] = useState(() => resolveCategoryId(categories, 'other'));
  const [queueId, setQueueId] = useState<string | null>(settings.default_queue_id || 'main');
  const [connections, setConnections] = useState(settings.default_connections || 8);
  const [startMode, setStartMode] = useState<StartMode>('start_now');
  const [checksumAlgo, setChecksumAlgo] = useState<ChecksumAlgo>('sha256');
  const [expectedChecksum, setExpectedChecksum] = useState('');
  const [postActionType, setPostActionType] = useState<'none' | 'open_file' | 'open_folder' | 'rename_by_template'>('none');
  const [renameTemplate, setRenameTemplate] = useState('{name}_{date}.{ext}');
  const [capturedMeta, setCapturedMeta] = useState<{
    headers?: Record<string, string>;
    cookies?: string | null;
    referer?: string | null;
    user_agent?: string | null;
  }>({});

  // Probing state
  const [probing, setProbing] = useState(false);
  const [probeResult, setProbeResult] = useState<ProbeResult | null>(null);
  const [probeError, setProbeError] = useState<string | null>(null);
  const [mediaProbeResult, setMediaProbeResult] = useState<MediaProbeResult | null>(null);
  const [selectedFormatId, setSelectedFormatId] = useState<string | null>(null);
  const [mediaType, setMediaType] = useState<string | null>(null);
  const [torrentBytesB64, setTorrentBytesB64] = useState<string | null>(null);

  // Batch pattern & file import state
  const [batchPattern, setBatchPattern] = useState('');
  const [expandedUrls, setExpandedUrls] = useState<string[]>([]);
  const [expanding, setExpanding] = useState(false);
  const [importSourceLabel, setImportSourceLabel] = useState<string | null>(null);
  const [batchError, setBatchError] = useState<string | null>(null);

  // Submitting
  const [submitting, setSubmitting] = useState(false);

  const prevOpenRef = useRef(false);
  const probeSeqRef = useRef(0);

  // Detected protocol / stream kind
  const detectedProtocol = React.useMemo(() => {
    const trimmed = url.trim().toLowerCase();
    if (trimmed.startsWith('magnet:')) return 'MAGNET';
    if (trimmed.endsWith('.torrent') || mediaType === 'torrent') return 'TORRENT';
    if (trimmed.includes('.m3u8') || mediaType === 'hls') return 'HLS';
    if (trimmed.includes('.mpd') || mediaType === 'dash') return 'DASH';
    if (trimmed.startsWith('ftp://') || mediaType === 'ftp') return 'FTP';
    if (isVideoDomainOrYtdlp(url, mediaType)) return 'VIDEO';
    return null;
  }, [url, mediaType]);

  // Escape handler when dialog is open
  useEffect(() => {
    if (!addDialogOpen) return;
    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        handleClose();
      }
    };
    window.addEventListener('keydown', handleKeyDown, true);
    return () => window.removeEventListener('keydown', handleKeyDown, true);
  }, [addDialogOpen]);

  // Initialize fields ONLY on open transition (prevents background settings updates from wiping user input)
  useEffect(() => {
    const wasOpen = prevOpenRef.current;
    prevOpenRef.current = addDialogOpen;
    if (!addDialogOpen || wasOpen) return;

    const latestState = useFluxaStore.getState();
    const latestSettings = latestState.settings;
    const latestCategories = latestState.categories;

    setDestinationDir(latestSettings.default_download_dir);
    setCategoryId(resolveCategoryId(latestCategories, 'other'));
    setConnections(latestSettings.default_connections || 8);
    setQueueId(latestSettings.default_queue_id || 'main');
    setStartMode('start_now');
    setTorrentBytesB64(null);

    const pending = latestState.pendingCaptureRequest;
    if (pending) {
      setUrl(pending.url);
      if (pending.file_name) {
        setFileName(pending.file_name);
      }
      if (pending.dir) {
        setDestinationDir(pending.dir);
      }
      if (pending.queue_id) {
        setQueueId(pending.queue_id);
      }
      if (pending.max_connections) {
        setConnections(pending.max_connections);
      }
      if (pending.media_type) {
        setMediaType(pending.media_type);
      }
      if (pending.torrent_bytes_b64) {
        setTorrentBytesB64(pending.torrent_bytes_b64);
        setCategoryId(resolveCategoryId(latestCategories, 'torrents'));
      }
      // Always default to 'start_now' for the primary submit action when prefilling from capture
      setStartMode('start_now');
      const nextMeta = {
        headers: pending.headers,
        cookies: pending.cookies,
        referer: pending.referer,
        user_agent: pending.user_agent,
      };
      setCapturedMeta(nextMeta);
      if (!pending.torrent_bytes_b64) {
        handleProbe(pending.url, pending.media_type, nextMeta);
      }
      clearPendingCaptureRequest();
    } else if (latestSettings.clipboard_monitor) {
      const tryReadClipboard = async () => {
        try {
          const text = (await navigator.clipboard.readText())?.trim();
          if (text && isSupportedDownloadUrl(text)) {
            setUrl(text);
          }
        } catch {
          // Clipboard read permission might be denied
        }
      };

      tryReadClipboard();
    }
  }, [addDialogOpen, clearPendingCaptureRequest]);

  const handleProbe = async (
    targetUrl?: string,
    overrideMediaType?: string | null,
    overrideMeta?: {
      headers?: Record<string, string>;
      cookies?: string | null;
      referer?: string | null;
      user_agent?: string | null;
    }
  ) => {
    const probeTarget = (targetUrl || url).trim();
    if (!probeTarget) return;

    const seq = ++probeSeqRef.current;
    setProbing(true);
    setProbeError(null);

    const effectiveMediaType = overrideMediaType !== undefined ? overrideMediaType : mediaType;
    const effectiveMeta = overrideMeta ?? capturedMeta;
    const isVideo = isVideoDomainOrYtdlp(probeTarget, effectiveMediaType);

    if (isVideo) {
      try {
        const mediaRes = await coreClient.dispatch('probe_media_url', {
          url: probeTarget,
          cookies: effectiveMeta.cookies || undefined,
          referrer: effectiveMeta.referer || undefined,
          user_agent: effectiveMeta.user_agent || undefined,
        });
        if (probeSeqRef.current !== seq) return;
        setMediaProbeResult(mediaRes);
        setMediaType('ytdlp');
        if (mediaRes.formats && mediaRes.formats.length > 0) {
          const first = mediaRes.formats[0];
          setSelectedFormatId(first.format_id);
          setFileName(`${mediaRes.title}.${first.ext}`);
        } else {
          setFileName(mediaRes.title);
        }
        setCategoryId(resolveCategoryId(useFluxaStore.getState().categories, 'video'));
        return;
      } catch (err: any) {
        if (probeSeqRef.current !== seq) return;
        const errMsg = err?.message || String(err);
        if (errMsg.includes('yt-dlp') || errMsg.includes('not found')) {
          setProbeError('yt-dlp not detected. Please install or configure yt-dlp in Settings > Media Tools.');
        } else {
          setProbeError('Failed to probe media with yt-dlp: ' + errMsg);
        }
        return;
      } finally {
        if (probeSeqRef.current === seq) {
          setProbing(false);
        }
      }
    }

    try {
      const res = await coreClient.dispatch('probe_url', {
        url: probeTarget,
        headers: effectiveMeta.headers || {},
        cookies: effectiveMeta.cookies || undefined,
      });
      if (probeSeqRef.current !== seq) return;
      setProbeResult(res);
      setFileName(res.file_name);
      if (res.suggested_category_id) {
        const cats = useFluxaStore.getState().categories;
        const matched = cats.find(
          (c) => c.id === res.suggested_category_id || c.id === `cat-${res.suggested_category_id}`
        );
        setCategoryId(matched ? matched.id : res.suggested_category_id);
      }
    } catch {
      if (probeSeqRef.current !== seq) return;
      setProbeError('Failed to inspect remote URL. Server may be unreachable.');
    } finally {
      if (probeSeqRef.current === seq) {
        setProbing(false);
      }
    }
  };

  const handleSelectFormat = (formatId: string) => {
    setSelectedFormatId(formatId);
    if (mediaProbeResult) {
      const fmt = mediaProbeResult.formats.find((f) => f.format_id === formatId);
      if (fmt) {
        setFileName(`${mediaProbeResult.title}.${fmt.ext}`);
      }
    }
  };

  const handlePickDirectory = async () => {
    const dir = await coreClient.pickFolder!(destinationDir);
    if (dir) {
      setDestinationDir(dir);
    }
  };

  const handleExpandPattern = async () => {
    if (!batchPattern.trim()) return;
    setBatchError(null);
    setImportSourceLabel(null);
    setExpanding(true);
    try {
      const res = await coreClient.dispatch('expand_batch_pattern', {
        pattern: batchPattern.trim(),
      });
      setExpandedUrls(Array.isArray(res) ? res : []);
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      setExpandedUrls([]);
      setBatchError(msg || 'Invalid batch pattern.');
    } finally {
      setExpanding(false);
    }
  };

  const handleSubmitSingle = async (e: React.FormEvent) => {
    e.preventDefault();
    const trimmedUrl = url.trim();
    if (!trimmedUrl) return;
    if (!torrentBytesB64 && !isSupportedDownloadUrl(trimmedUrl)) {
      setProbeError('Enter a valid http://, https://, ftp://, or magnet: URL, or choose a .torrent file.');
      return;
    }

    setSubmitting(true);
    setProbeError(null);
    try {
      const postAction: PostDownloadAction =
        postActionType === 'open_file'
          ? { type: 'open_file' }
          : postActionType === 'open_folder'
          ? { type: 'open_folder' }
          : postActionType === 'rename_by_template'
          ? { type: 'rename_by_template', value: renameTemplate.trim() || '{name}.{ext}' }
          : { type: 'none' };

      const isVideo = isVideoDomainOrYtdlp(url, mediaType);
      const chosenFmt = mediaProbeResult?.formats.find((f) => f.format_id === selectedFormatId);

      let effectiveFileName: string | undefined = fileName.trim() || undefined;
      const isTorrentOrMagnet =
        mediaType === 'torrent' ||
        mediaType === 'magnet' ||
        url.trim().toLowerCase().startsWith('magnet:') ||
        url.trim().toLowerCase().endsWith('.torrent') ||
        !!torrentBytesB64;
      if (effectiveFileName && isTorrentOrMagnet) {
        if (
          effectiveFileName.toLowerCase().endsWith('.torrent') ||
          effectiveFileName === 'magnet-download'
        ) {
          effectiveFileName = undefined;
        }
      }

      const req: AddDownloadRequest = {
        url: url.trim(),
        file_name: effectiveFileName,
        dir: destinationDir || undefined,
        category_id: categoryId || undefined,
        queue_id: queueId || undefined,
        max_connections: connections,
        start_mode: startMode,
        checksum_algo: expectedChecksum.trim() ? checksumAlgo : undefined,
        expected_checksum: expectedChecksum.trim() || undefined,
        post_action: postAction,
        known_size: chosenFmt?.filesize_approx ?? probeResult?.size ?? undefined,
        headers: capturedMeta.headers,
        cookies: capturedMeta.cookies || undefined,
        referer: capturedMeta.referer || undefined,
        user_agent: capturedMeta.user_agent || undefined,
        media_type: mediaType || (isVideo ? 'ytdlp' : undefined),
        media_format_id: selectedFormatId || undefined,
        torrent_bytes_b64: torrentBytesB64 || undefined,
      };

      await coreClient.dispatch('add_download', req);
      handleClose();
    } catch (err) {
      console.error('[AddDownloadDialog] Submission error:', err);
      setProbeError(err instanceof Error ? err.message : String(err));
    } finally {
      setSubmitting(false);
    }
  };

  const handleSubmitBatch = async (e: React.FormEvent) => {
    e.preventDefault();
    if (expandedUrls.length === 0) return;

    setSubmitting(true);
    setProbeError(null);
    setBatchError(null);
    try {
      const requests: AddDownloadRequest[] = expandedUrls.map((u) => ({
        url: u,
        dir: destinationDir || undefined,
        queue_id: queueId || undefined,
        max_connections: connections,
        start_mode: startMode,
      }));

      await coreClient.dispatch('add_batch', { requests });
      handleClose();
    } catch (err) {
      console.error('[AddDownloadDialog] Batch error:', err);
      const msg = err instanceof Error ? err.message : String(err);
      setProbeError(msg);
      setBatchError(msg);
    } finally {
      setSubmitting(false);
    }
  };

  const handleImportBatchFile = async (e: React.ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    e.target.value = '';
    if (!file) return;

    const MAX_IMPORT_FILE_BYTES = 5 * 1024 * 1024;
    if (file.size > MAX_IMPORT_FILE_BYTES) {
      setExpandedUrls([]);
      setImportSourceLabel(null);
      setBatchError(`File "${file.name}" exceeds the 5 MiB import size limit.`);
      return;
    }

    setBatchError(null);
    setExpanding(true);
    try {
      const content = await file.text();
      const ext = file.name.split('.').pop()?.toLowerCase() || 'txt';
      const format = ext === 'ef2' || ext === 'json' ? ext : 'txt';
      const imported = await coreClient.dispatch('import_external_urls', { format, content });
      const list = Array.isArray(imported) ? imported : [];
      if (list.length === 0) {
        setBatchError(`No valid download URLs found in ${file.name}.`);
      } else {
        setExpandedUrls(list);
        setImportSourceLabel(`Imported from ${file.name}`);
      }
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      setBatchError(msg || 'Failed to import URLs from file.');
    } finally {
      setExpanding(false);
    }
  };

  const handleClose = () => {
    probeSeqRef.current += 1;
    setProbing(false);
    setAddDialogOpen(false);
    clearPendingCaptureRequest();
    setCapturedMeta({});
    setUrl('');
    setFileName('');
    setProbeResult(null);
    setProbeError(null);
    setMediaProbeResult(null);
    setSelectedFormatId(null);
    setMediaType(null);
    setTorrentBytesB64(null);
    setBatchPattern('');
    setExpandedUrls([]);
    setImportSourceLabel(null);
    setBatchError(null);
    setExpectedChecksum('');
  };

  if (!addDialogOpen) return null;

  const checksumAlgoLabel =
    checksumAlgo === 'sha256'
      ? 'SHA-256'
      : checksumAlgo === 'sha512'
      ? 'SHA-512'
      : checksumAlgo === 'sha1'
      ? 'SHA-1'
      : 'MD5';

  const singleSubmitLabel = submitting
    ? 'Adding...'
    : startMode === 'add_to_queue'
    ? 'Add to Queue'
    : startMode === 'save_for_later'
    ? 'Save (Paused)'
    : 'Download Now';

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center p-4 bg-base/60 backdrop-blur-sm animate-in fade-in duration-150">
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby="add-download-title"
        data-testid="add-download-dialog"
        className="glass-panel w-full max-w-xl rounded-card shadow-glass border border-border flex flex-col overflow-hidden animate-in zoom-in-95 duration-150"
      >
        {/* Dialog Header */}
        <div className="h-12 border-b border-border bg-surface px-4 flex items-center justify-between select-none">
          <div className="flex items-center gap-2">
            <div className="p-1 rounded-control bg-accent-primary/10 text-accent-primary">
              <Sparkles className="w-4 h-4" />
            </div>
            <h2 id="add-download-title" className="text-sm font-semibold text-content-primary">
              Add New Download
            </h2>
          </div>

          <div className="flex items-center gap-2">
            {/* Tab switch */}
            <div className="flex items-center bg-surface-active rounded-control p-0.5 border border-border text-xs">
              <button
                type="button"
                onClick={() => setTab('single')}
                className={`px-2.5 py-1 rounded-control font-medium transition-colors ${
                  tab === 'single' ? 'bg-surface text-accent-primary shadow-sm' : 'text-content-muted hover:text-content-primary'
                }`}
              >
                <div className="flex items-center gap-1.5">
                  <LinkIcon className="w-3.5 h-3.5" />
                  <span>Single URL</span>
                </div>
              </button>
              <button
                type="button"
                onClick={() => setTab('batch')}
                className={`px-2.5 py-1 rounded-control font-medium transition-colors ${
                  tab === 'batch' ? 'bg-surface text-accent-primary shadow-sm' : 'text-content-muted hover:text-content-primary'
                }`}
              >
                <div className="flex items-center gap-1.5">
                  <ListPlus className="w-3.5 h-3.5" />
                  <span>Batch Pattern</span>
                </div>
              </button>
            </div>

            <button
              type="button"
              onClick={handleClose}
              aria-label="Close Add Download dialog"
              className="text-content-muted hover:text-content-primary p-1 rounded-control transition-colors"
            >
              <X className="w-4 h-4" />
            </button>
          </div>
        </div>

        {/* Tab 1: Single URL */}
        {tab === 'single' ? (
          <form onSubmit={handleSubmitSingle} noValidate className="p-5 flex flex-col gap-4 overflow-y-auto max-h-[80vh]">
            {/* URL Input */}
            <div>
              <div className="flex items-center justify-between mb-1">
                <label className="text-xs font-medium text-content-secondary">
                  Download URL / Magnet Link
                </label>
                {detectedProtocol && (
                  <span
                    data-testid={`badge-${detectedProtocol.toLowerCase()}`}
                    className={`text-[10px] font-bold tracking-wider px-2 py-0.5 rounded-full border ${
                      detectedProtocol === 'MAGNET'
                        ? 'bg-purple-500/15 text-purple-400 border-purple-500/30'
                        : detectedProtocol === 'TORRENT'
                        ? 'bg-cyan-500/15 text-cyan-400 border-cyan-500/30'
                        : detectedProtocol === 'HLS'
                        ? 'bg-amber-500/15 text-amber-400 border-amber-500/30'
                        : detectedProtocol === 'DASH'
                        ? 'bg-orange-500/15 text-orange-400 border-orange-500/30'
                        : detectedProtocol === 'FTP'
                        ? 'bg-blue-500/15 text-blue-400 border-blue-500/30'
                        : 'bg-rose-500/15 text-rose-400 border-rose-500/30'
                    }`}
                  >
                    {detectedProtocol}
                  </span>
                )}
              </div>
              <div className="flex gap-2">
                <input
                  type="text"
                  required
                  value={url}
                  onChange={(e) => {
                    const val = e.target.value;
                    probeSeqRef.current += 1;
                    setProbing(false);
                    setUrl(val);
                    setTorrentBytesB64(null);
                    setProbeResult(null);
                    setMediaProbeResult(null);
                    setSelectedFormatId(null);
                    setProbeError(null);
                    const lower = val.trim().toLowerCase();
                    if (lower.startsWith('magnet:') || lower.endsWith('.torrent')) {
                      const cat = categories.find((c) => c.id === 'cat-torrents' || c.id === 'torrents');
                      if (cat) setCategoryId(cat.id);
                    }
                    if (lower.startsWith('magnet:')) {
                      setMediaType('magnet');
                      try {
                        const rawQuery = val.split('?')[1];
                        if (rawQuery) {
                          const params = new URLSearchParams(rawQuery);
                          const dn = params.get('dn');
                          if (dn && dn.trim()) {
                            setFileName(dn.trim());
                          } else {
                            const xt = params.get('xt') || '';
                            const hashMatch =
                              xt.match(/urn:btih:([a-zA-Z0-9]+)/i) ||
                              xt.match(/urn:btmh:([a-zA-Z0-9]+)/i);
                            if (hashMatch && hashMatch[1]) {
                              setFileName(`torrent-${hashMatch[1].slice(0, 8)}`);
                            }
                          }
                        }
                      } catch {}
                    } else if (lower.endsWith('.torrent')) {
                      setMediaType('torrent');
                    } else {
                      setMediaType(null);
                    }
                  }}
                  placeholder="https://example.com/file.iso, magnet:?xt=urn:btih:..., ftp://..."
                  className="flex-1 glass-input text-xs"
                />
                <label
                  className="glass-btn h-9 px-2.5 text-xs text-content-secondary hover:text-content-primary font-medium shrink-0 cursor-pointer flex items-center gap-1.5"
                  title="Select or drop local .torrent file"
                >
                  <FileUp className="w-3.5 h-3.5" />
                  <span>.torrent</span>
                  <input
                    type="file"
                    accept=".torrent"
                    onChange={async (e) => {
                      const file = e.target.files?.[0];
                      e.target.value = '';
                      if (file) {
                        if (file.size > MAX_TORRENT_FILE_BYTES) {
                          setProbeError('Torrent file exceeds the 10 MiB safety limit.');
                          return;
                        }
                        setProbeError(null);
                        setProbeResult(null);
                        setMediaProbeResult(null);
                        setSelectedFormatId(null);
                        setUrl(file.name);
                        const strippedName = file.name.replace(/\.torrent$/i, '');
                        setFileName(strippedName);
                        setMediaType('torrent');
                        const cat = categories.find((c) => c.id === 'cat-torrents' || c.id === 'torrents');
                        if (cat) setCategoryId(cat.id);
                        try {
                          const buffer = await file.arrayBuffer();
                          const bytes = new Uint8Array(buffer);
                          let binary = '';
                          const chunkSize = 8192;
                          for (let i = 0; i < bytes.length; i += chunkSize) {
                            const chunk = bytes.subarray(i, i + chunkSize);
                            binary += String.fromCharCode.apply(null, chunk as unknown as number[]);
                          }
                          const b64 = btoa(binary);
                          setTorrentBytesB64(b64);
                        } catch (err) {
                          console.error('Failed to read .torrent file:', err);
                          setProbeError('Failed to read the selected .torrent file.');
                        }
                      }
                    }}
                    className="hidden"
                  />
                </label>
                <button
                  type="button"
                  onClick={() => handleProbe()}
                  disabled={probing || !url.trim()}
                  className="glass-btn h-9 px-3 text-xs text-content-primary font-medium shrink-0 disabled:opacity-50"
                  title="Query remote server headers and size"
                >
                  <Search className="w-3.5 h-3.5 mr-1" />
                  <span>{probing ? 'Inspecting...' : 'Inspect'}</span>
                </button>
              </div>
              {probeError && (
                <div className="text-[11px] text-status-error flex items-center gap-1 mt-1">
                  <AlertCircle className="w-3.5 h-3.5 shrink-0" />
                  <span>{probeError}</span>
                </div>
              )}
            </div>

            {/* Media Quality Picker Card */}
            {mediaProbeResult && (
              <div className="glass-card p-3 bg-surface/70 border border-accent-primary/20 text-xs flex flex-col gap-3">
                <div className="flex gap-3">
                  {mediaProbeResult.thumbnail_url && (
                    <img
                      src={mediaProbeResult.thumbnail_url}
                      alt={mediaProbeResult.title}
                      className="w-24 h-16 object-cover rounded border border-border shrink-0"
                    />
                  )}
                  <div className="flex-1 min-w-0 flex flex-col justify-center">
                    <span className="font-semibold text-content-primary truncate" title={mediaProbeResult.title}>
                      {mediaProbeResult.title}
                    </span>
                    <div className="flex items-center gap-2 text-[11px] text-content-muted mt-0.5">
                      {mediaProbeResult.uploader && <span>{mediaProbeResult.uploader}</span>}
                      {mediaProbeResult.uploader && mediaProbeResult.duration_secs && <span>•</span>}
                      {mediaProbeResult.duration_secs && <span>{formatDuration(mediaProbeResult.duration_secs)}</span>}
                    </div>
                  </div>
                </div>

                <div>
                  <label className="block text-xs font-medium text-content-secondary mb-1.5">
                    Select Quality / Stream
                  </label>
                  <div className="flex flex-col gap-1.5 max-h-48 overflow-y-auto pr-1">
                    {mediaProbeResult.formats.map((fmt) => {
                      const isSelected = selectedFormatId === fmt.format_id;
                      return (
                        <button
                          key={fmt.format_id}
                          type="button"
                          onClick={() => handleSelectFormat(fmt.format_id)}
                          className={`flex items-center justify-between p-2 rounded-control border text-left transition-all ${
                            isSelected
                              ? 'border-accent-primary bg-accent-primary/15 text-accent-primary'
                              : 'border-border text-content-secondary hover:text-content-primary hover:bg-surface-hover'
                          }`}
                        >
                          <div className="flex items-center gap-2 min-w-0">
                            <span className="font-medium text-xs truncate">{fmt.label}</span>
                            {fmt.needs_ffmpeg_merge && (
                              <span className="text-[10px] px-1.5 py-0.5 rounded bg-surface-active text-content-muted border border-border shrink-0">
                                Requires ffmpeg merge
                              </span>
                            )}
                          </div>
                          <div className="flex items-center gap-2 shrink-0 text-[11px] font-mono">
                            {fmt.filesize_approx ? (
                              <span>~{formatBytes(fmt.filesize_approx)}</span>
                            ) : null}
                          </div>
                        </button>
                      );
                    })}
                  </div>
                </div>
              </div>
            )}

            {/* Probe info banner */}
            {!mediaProbeResult && probeResult && (
              <div className="glass-card p-3 bg-surface/70 border border-accent-primary/20 text-xs flex flex-col gap-1.5">
                <div className="flex items-center justify-between">
                  <span className="font-semibold text-content-primary">{probeResult.file_name}</span>
                  <span className="font-mono text-accent-secondary font-medium">
                    {formatBytes(probeResult.size)}
                  </span>
                </div>
                <div className="flex items-center gap-3 text-[11px] text-content-muted">
                  <span className="flex items-center gap-1 text-status-success">
                    <CheckCircle2 className="w-3 h-3" />
                    <span>{probeResult.accept_ranges ? 'Accelerated Segmentation' : 'Single Stream'}</span>
                  </span>
                  <span>|</span>
                  <span>{probeResult.content_type || 'octet-stream'}</span>
                </div>
              </div>
            )}

            {/* File Name & Destination */}
            <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
              <div>
                <label className="block text-xs font-medium text-content-secondary mb-1">
                  File Name
                </label>
                <input
                  type="text"
                  value={fileName}
                  onChange={(e) => setFileName(e.target.value)}
                  placeholder="filename.ext"
                  className="w-full glass-input text-xs"
                />
              </div>

              <div>
                <label className="block text-xs font-medium text-content-secondary mb-1">
                  Save To Folder
                </label>
                <div className="flex gap-1.5">
                  <input
                    type="text"
                    value={destinationDir}
                    onChange={(e) => setDestinationDir(e.target.value)}
                    className="flex-1 glass-input text-xs truncate"
                  />
                  <button
                    type="button"
                    onClick={handlePickDirectory}
                    className="glass-btn h-9 w-9 p-0 shrink-0 text-content-secondary hover:text-content-primary"
                    title="Browse Folder"
                  >
                    <FolderOpen className="w-4 h-4" />
                  </button>
                </div>
              </div>
            </div>

            {/* Category & Connections */}
            <div className="grid grid-cols-1 sm:grid-cols-3 gap-3">
              <div>
                <label className="block text-xs font-medium text-content-secondary mb-1">
                  Category
                </label>
                <select
                  value={categoryId}
                  onChange={(e) => setCategoryId(e.target.value)}
                  className="w-full glass-input text-xs bg-surface text-content-primary"
                >
                  {categories.map((c) => (
                    <option key={c.id} value={c.id} className="bg-base text-content-primary">
                      {c.name}
                    </option>
                  ))}
                </select>
              </div>

              <div>
                <label className="block text-xs font-medium text-content-secondary mb-1">
                  Queue
                </label>
                <select
                  value={queueId || ''}
                  onChange={(e) => setQueueId(e.target.value || null)}
                  className="w-full glass-input text-xs bg-surface text-content-primary"
                >
                  <option value="" className="bg-base text-content-primary">None (Immediate)</option>
                  {queues.map((q) => (
                    <option key={q.id} value={q.id} className="bg-base text-content-primary">
                      {q.name}
                    </option>
                  ))}
                </select>
              </div>

              <div>
                <label className="block text-xs font-medium text-content-secondary mb-1">
                  Connections: <span className="font-mono text-accent-primary font-bold">{connections}</span>
                </label>
                <input
                  type="range"
                  min="1"
                  max="32"
                  value={connections}
                  onChange={(e) => setConnections(parseInt(e.target.value, 10))}
                  className="w-full accent-accent-primary mt-2"
                />
              </div>
            </div>

            {/* Start Mode Options */}
            <div>
              <label className="block text-xs font-medium text-content-secondary mb-1.5">
                Download Action
              </label>
              <div className="grid grid-cols-3 gap-2">
                <button
                  type="button"
                  onClick={() => setStartMode('start_now')}
                  className={`px-3 py-2 rounded-control text-xs font-medium border text-center transition-all ${
                    startMode === 'start_now'
                      ? 'border-accent-primary bg-accent-primary/15 text-accent-primary'
                      : 'border-border text-content-muted hover:text-content-primary hover:bg-surface-hover'
                  }`}
                >
                  Start Now
                </button>
                <button
                  type="button"
                  onClick={() => setStartMode('add_to_queue')}
                  className={`px-3 py-2 rounded-control text-xs font-medium border text-center transition-all ${
                    startMode === 'add_to_queue'
                      ? 'border-accent-primary bg-accent-primary/15 text-accent-primary'
                      : 'border-border text-content-muted hover:text-content-primary hover:bg-surface-hover'
                  }`}
                >
                  Add to Queue
                </button>
                <button
                  type="button"
                  onClick={() => setStartMode('save_for_later')}
                  className={`px-3 py-2 rounded-control text-xs font-medium border text-center transition-all ${
                    startMode === 'save_for_later'
                      ? 'border-accent-primary bg-accent-primary/15 text-accent-primary'
                      : 'border-border text-content-muted hover:text-content-primary hover:bg-surface-hover'
                  }`}
                >
                  Save (Paused)
                </button>
              </div>
            </div>

            {/* Checksum & Post Action */}
            <div className="grid grid-cols-1 sm:grid-cols-2 gap-3 pt-1 border-t border-border">
              <div>
                <label className="block text-xs font-medium text-content-secondary mb-1">
                  Expected Checksum (Optional)
                </label>
                <div className="flex gap-1.5">
                  <select
                    value={checksumAlgo}
                    onChange={(e) => setChecksumAlgo(e.target.value as ChecksumAlgo)}
                    className="glass-input text-xs w-24 bg-surface text-content-primary"
                  >
                    <option value="sha256" className="bg-base text-content-primary">SHA-256</option>
                    <option value="sha1" className="bg-base text-content-primary">SHA-1</option>
                    <option value="md5" className="bg-base text-content-primary">MD5</option>
                    <option value="sha512" className="bg-base text-content-primary">SHA-512</option>
                  </select>
                  <input
                    type="text"
                    value={expectedChecksum}
                    onChange={(e) => setExpectedChecksum(e.target.value)}
                    placeholder={`Paste ${checksumAlgoLabel} hash`}
                    className="flex-1 glass-input text-xs font-mono"
                  />
                </div>
              </div>

              <div>
                <label htmlFor="add-post-action-select" className="block text-xs font-medium text-content-secondary mb-1">
                  After Download / Post-Action
                </label>
                <select
                  id="add-post-action-select"
                  data-testid="add-post-action-select"
                  value={postActionType}
                  onChange={(e) => setPostActionType(e.target.value as typeof postActionType)}
                  className="w-full glass-input text-xs bg-surface text-content-primary"
                >
                  <option value="none" className="bg-base text-content-primary">None</option>
                  <option value="open_file" className="bg-base text-content-primary">Open File</option>
                  <option value="open_folder" className="bg-base text-content-primary">Open Folder</option>
                  <option value="rename_by_template" className="bg-base text-content-primary">Rename by template</option>
                </select>
              </div>
            </div>

            {/* Template options with live preview */}
            {postActionType === 'rename_by_template' && (
              <div data-testid="rename-template-container" className="p-2.5 rounded-control bg-surface border border-border space-y-2">
                <div className="flex items-center justify-between">
                  <label htmlFor="rename-template-input" className="text-[11px] font-semibold text-content-primary">
                    Rename Template
                  </label>
                  <span className="text-[10px] text-content-muted">Click token to append</span>
                </div>
                <input
                  id="rename-template-input"
                  data-testid="rename-template-input"
                  type="text"
                  value={renameTemplate}
                  onChange={(e) => setRenameTemplate(e.target.value)}
                  placeholder="{name}_{date}.{ext}"
                  className="w-full glass-input text-xs font-mono"
                />
                {/* Token Chips */}
                <div className="flex flex-wrap gap-1">
                  {RENAME_TEMPLATE_TOKENS.map((t) => (
                    <button
                      key={t.token}
                      type="button"
                      title={t.description}
                      onClick={() => setRenameTemplate((prev) => prev + t.token)}
                      className="px-1.5 py-0.5 rounded bg-surface-hover hover:bg-accent-primary/20 hover:text-accent-primary border border-border text-[10px] font-mono text-content-secondary transition-colors"
                    >
                      {t.token}
                    </button>
                  ))}
                </div>
                {/* Live Preview */}
                <div className="p-2 rounded bg-surface-active/50 border border-border/80 flex items-center justify-between text-[11px]">
                  <span className="text-content-muted">Live Preview:</span>
                  <span data-testid="rename-template-preview" className="font-mono font-medium text-accent-primary truncate max-w-[280px]">
                    {expandRenameTemplate(renameTemplate, fileName || 'download.bin', url || 'https://example.com/download.bin', categoryId)}
                  </span>
                </div>
              </div>
            )}

            {/* Submit & Cancel Buttons */}
            <div className="flex items-center justify-end gap-2.5 pt-3 border-t border-border mt-1">
              <button
                type="button"
                onClick={handleClose}
                className="glass-btn h-9 px-4 text-xs font-medium text-content-secondary hover:text-content-primary"
              >
                Cancel
              </button>
              <button
                type="submit"
                disabled={submitting || !url.trim()}
                className="gradient-btn h-9 px-5 text-xs font-semibold rounded-control disabled:opacity-50"
              >
                <span>{singleSubmitLabel}</span>
              </button>
            </div>
          </form>
        ) : (
          /* Tab 2: Batch Pattern & File Import */
          <form onSubmit={handleSubmitBatch} className="p-5 flex flex-col gap-4 overflow-y-auto max-h-[80vh]">
            <div>
              <label htmlFor="batch-pattern-input" className="block text-xs font-medium text-content-secondary mb-1">
                Batch Pattern Expression
              </label>
              <div className="flex gap-2">
                <input
                  id="batch-pattern-input"
                  data-testid="batch-pattern-input"
                  type="text"
                  value={batchPattern}
                  onChange={(e) => {
                    setBatchPattern(e.target.value);
                    setImportSourceLabel(null);
                    setBatchError(null);
                  }}
                  placeholder="https://example.com/gallery/img[001-050].jpg"
                  className="flex-1 glass-input text-xs font-mono"
                />
                <button
                  type="button"
                  data-testid="batch-expand-btn"
                  onClick={handleExpandPattern}
                  disabled={expanding || !batchPattern.trim()}
                  className="glass-btn h-9 px-3 text-xs text-content-primary font-medium shrink-0 disabled:opacity-50"
                >
                  <Layers className="w-3.5 h-3.5 mr-1" />
                  <span>{expanding ? 'Expanding...' : 'Expand'}</span>
                </button>
              </div>
              <p className="text-[11px] text-content-muted mt-1">
                Supports numeric ranges e.g. <code className="text-accent-secondary">[01-20]</code> and letter ranges e.g. <code className="text-accent-secondary">[a-z]</code>
              </p>
            </div>

            {/* File Import (.ef2 / .json / .txt) */}
            <div className="flex items-center justify-between gap-2 p-2.5 rounded-control bg-surface border border-border">
              <div className="text-xs">
                <div className="font-medium text-content-primary">Import URL List</div>
                <div className="text-[11px] text-content-muted">
                  Load links from IDM <code className="font-mono">.ef2</code>, <code className="font-mono">.json</code>, or <code className="font-mono">.txt</code> files
                </div>
              </div>
              <label className="glass-btn h-8 px-3 text-xs font-medium text-content-primary cursor-pointer inline-flex items-center gap-1.5 shrink-0">
                <FileUp className="w-3.5 h-3.5 text-accent-primary" />
                <span>Import File</span>
                <input
                  type="file"
                  accept=".ef2,.json,.txt,text/plain,application/json"
                  data-testid="batch-import-file-input"
                  onChange={handleImportBatchFile}
                  className="sr-only"
                />
              </label>
            </div>

            {batchError && (
              <div
                role="alert"
                className="flex items-center gap-2 px-3 py-2 rounded-control border border-status-error/40 bg-status-error/10 text-status-error text-xs"
              >
                <AlertCircle className="w-4 h-4 shrink-0" />
                <span>{batchError}</span>
              </div>
            )}

            {/* Destination folder & target queue for batch */}
            <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
              <div>
                <label htmlFor="batch-save-dir" className="block text-xs font-medium text-content-secondary mb-1">
                  Save To Folder
                </label>
                <div className="flex gap-1.5">
                  <input
                    id="batch-save-dir"
                    type="text"
                    value={destinationDir}
                    onChange={(e) => setDestinationDir(e.target.value)}
                    placeholder="Default download directory"
                    className="flex-1 glass-input text-xs"
                  />
                  <button
                    type="button"
                    onClick={async () => {
                      const picked = await coreClient.pickFolder!(destinationDir);
                      if (picked) setDestinationDir(picked);
                    }}
                    title="Browse folder"
                    aria-label="Browse folder"
                    className="glass-btn h-9 w-9 p-0 shrink-0 text-content-secondary hover:text-content-primary"
                  >
                    <FolderOpen className="w-4 h-4" />
                  </button>
                </div>
              </div>

              <div>
                <label htmlFor="batch-queue-select" className="block text-xs font-medium text-content-secondary mb-1">
                  Target Queue
                </label>
                <select
                  id="batch-queue-select"
                  data-testid="batch-queue-select"
                  value={queueId || 'main'}
                  onChange={(e) => setQueueId(e.target.value)}
                  className="w-full glass-input text-xs bg-surface text-content-primary"
                >
                  {queues.length > 0 ? (
                    queues.map((q) => (
                      <option key={q.id} value={q.id} className="bg-base text-content-primary">
                        {q.name}
                      </option>
                    ))
                  ) : (
                    <option value="main" className="bg-base text-content-primary">
                      Main Queue
                    </option>
                  )}
                </select>
              </div>
            </div>

            {/* Batch Start Mode Picker */}
            <div>
              <label className="block text-xs font-medium text-content-secondary mb-1.5">
                Download Action
              </label>
              <div className="grid grid-cols-3 gap-2">
                <button
                  type="button"
                  onClick={() => setStartMode('start_now')}
                  className={`px-3 py-1.5 rounded-control text-xs font-medium border text-center transition-all ${
                    startMode === 'start_now'
                      ? 'border-accent-primary bg-accent-primary/15 text-accent-primary'
                      : 'border-border text-content-muted hover:text-content-primary hover:bg-surface-hover'
                  }`}
                >
                  Start Now
                </button>
                <button
                  type="button"
                  onClick={() => setStartMode('add_to_queue')}
                  className={`px-3 py-1.5 rounded-control text-xs font-medium border text-center transition-all ${
                    startMode === 'add_to_queue'
                      ? 'border-accent-primary bg-accent-primary/15 text-accent-primary'
                      : 'border-border text-content-muted hover:text-content-primary hover:bg-surface-hover'
                  }`}
                >
                  Add to Queue
                </button>
                <button
                  type="button"
                  onClick={() => setStartMode('save_for_later')}
                  className={`px-3 py-1.5 rounded-control text-xs font-medium border text-center transition-all ${
                    startMode === 'save_for_later'
                      ? 'border-accent-primary bg-accent-primary/15 text-accent-primary'
                      : 'border-border text-content-muted hover:text-content-primary hover:bg-surface-hover'
                  }`}
                >
                  Save (Paused)
                </button>
              </div>
            </div>

            {expandedUrls.length > 0 && (
              <div>
                <div className="flex items-center justify-between text-xs mb-1.5">
                  <span className="font-medium text-content-primary" data-testid="batch-preview-count">
                    {importSourceLabel ? `${importSourceLabel} (${expandedUrls.length} items)` : `Generated URLs (${expandedUrls.length} items)`}
                  </span>
                  <button
                    type="button"
                    onClick={() => {
                      setExpandedUrls([]);
                      setImportSourceLabel(null);
                    }}
                    className="text-[11px] text-content-muted hover:text-content-primary"
                  >
                    Clear
                  </button>
                </div>
                <div className="glass-panel rounded-control p-2 max-h-40 overflow-y-auto text-xs font-mono text-content-muted space-y-1">
                  {expandedUrls.map((u, i) => (
                    <div key={i} className="truncate hover:text-content-primary">
                      {i + 1}. {u}
                    </div>
                  ))}
                </div>
              </div>
            )}

            <div className="flex items-center justify-end gap-2.5 pt-3 border-t border-border">
              <button
                type="button"
                onClick={handleClose}
                className="glass-btn h-9 px-4 text-xs font-medium text-content-secondary hover:text-content-primary"
              >
                Cancel
              </button>
              <button
                type="submit"
                data-testid="batch-submit-btn"
                disabled={submitting || expandedUrls.length === 0}
                className="gradient-btn h-9 px-5 text-xs font-semibold rounded-control disabled:opacity-50"
              >
                <span>{submitting ? 'Adding...' : `Download ${expandedUrls.length} Files`}</span>
              </button>
            </div>
          </form>
        )}
      </div>
    </div>
  );
};
