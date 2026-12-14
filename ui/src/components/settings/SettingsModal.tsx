import React, { useState } from 'react';
import {
  X,
  Search,
  Settings as SettingsIcon,
  HardDrive,
  Network,
  Palette,
  Bell,
  Shield,
  Info,
  FolderOpen,
  Check,
  Globe,
  Film,
  AlertCircle,
  ExternalLink,
} from 'lucide-react';
import { useFluxaStore } from '../../store/useFluxaStore';
import { coreClient } from '../../lib/coreClient';
import { AppSettings, ConflictPolicy, NativeHostStatus, SidecarsStatus, ThemeMode } from '../../lib/types.gen';
import { APP_NAME, APP_VERSION, CHROMIUM_EXTENSION_ID } from '../../lib/brand.gen';

const FIREFOX_AMO_URL = 'https://addons.mozilla.org/firefox/addon/fluxa-integration/';

export const SettingsModal: React.FC = () => {
  const settings = useFluxaStore((s) => s.settings);
  const queues = useFluxaStore((s) => s.queues);
  const settingsOpen = useFluxaStore((s) => s.settingsOpen);
  const setSettingsOpen = useFluxaStore((s) => s.setSettingsOpen);
  const syncSavedSettings = useFluxaStore((s) => s.syncSavedSettings);
  const showErrorToast = useFluxaStore((s) => s.showErrorToast);

  const [activeSection, setActiveSection] = useState<'general' | 'connection' | 'appearance' | 'browser' | 'media' | 'notifications' | 'advanced' | 'about'>('general');
  const [searchQuery, setSearchQuery] = useState('');
  const [localSettings, setLocalSettings] = useState<AppSettings>(settings);
  const [saving, setSaving] = useState(false);
  const [saved, setSaved] = useState(false);
  const [updateCheckResult, setUpdateCheckResult] = useState<{ text: string; releaseUrl?: string } | null>(null);
  const [checkingUpdate, setCheckingUpdate] = useState(false);
  const [nativeHostStatus, setNativeHostStatus] = useState<NativeHostStatus | null>(null);
  const [sidecarStatus, setSidecarStatus] = useState<SidecarsStatus | null>(null);
  const [refreshingSidecars, setRefreshingSidecars] = useState(false);
  const [installingHost, setInstallingHost] = useState(false);
  const [hostActionMessage, setHostActionMessage] = useState<string | null>(null);
  const [extraChromiumIdsInput, setExtraChromiumIdsInput] = useState('');
  const [savingExtraChromiumIds, setSavingExtraChromiumIds] = useState(false);
  const saveCloseTimerRef = React.useRef<ReturnType<typeof setTimeout> | null>(null);

  React.useEffect(() => {
    return () => {
      if (saveCloseTimerRef.current !== null) {
        clearTimeout(saveCloseTimerRef.current);
        saveCloseTimerRef.current = null;
      }
    };
  }, []);

  React.useEffect(() => {
    setLocalSettings(settings);
  }, [settings]);

  React.useEffect(() => {
    if (!settingsOpen) return;
    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        setSettingsOpen(false);
      }
    };
    window.addEventListener('keydown', handleKeyDown, true);
    return () => window.removeEventListener('keydown', handleKeyDown, true);
  }, [settingsOpen, setSettingsOpen]);

  React.useEffect(() => {
    if (activeSection === 'browser' && settingsOpen) {
      coreClient
        .dispatch('get_native_host_status')
        .then((status) => {
          setNativeHostStatus(status);
          if (status?.extra_chromium_extension_ids) {
            setExtraChromiumIdsInput(status.extra_chromium_extension_ids.join(', '));
          }
        })
        .catch(() => {});
    }
    if (activeSection === 'media' && settingsOpen) {
      coreClient.dispatch('get_sidecar_status').then(setSidecarStatus).catch(() => {});
    }
  }, [activeSection, settingsOpen]);

  const handleRefreshSidecars = async () => {
    setRefreshingSidecars(true);
    try {
      const res = await coreClient.dispatch('get_sidecar_status');
      setSidecarStatus(res);
    } catch {
      // ignore
    } finally {
      setRefreshingSidecars(false);
    }
  };

  if (!settingsOpen) return null;

  const handlePickDirectory = async () => {
    const dir = await coreClient.pickFolder!(localSettings.default_download_dir);
    if (dir) {
      setLocalSettings((prev) => ({ ...prev, default_download_dir: dir }));
    }
  };

  const handlePickTempDirectory = async () => {
    const dir = await coreClient.pickFolder!(localSettings.temp_dir);
    if (dir) {
      setLocalSettings((prev) => ({ ...prev, temp_dir: dir }));
    }
  };

  const handleSave = async () => {
    if (saving) return;
    const rawRetries = Number(localSettings.max_network_retries);
    const sanitizedRetries = Number.isNaN(rawRetries) ? 0 : Math.max(0, Math.min(20, Math.floor(rawRetries)));
    const rawSpeedLimit = Number(localSettings.global_speed_limit_bps);
    const sanitizedSpeedLimit = localSettings.speed_limiter_enabled
      ? Number.isFinite(rawSpeedLimit) && rawSpeedLimit >= 1024
        ? Math.floor(rawSpeedLimit)
        : 10_000_000
      : Number.isFinite(rawSpeedLimit) && rawSpeedLimit >= 1024
      ? Math.floor(rawSpeedLimit)
      : localSettings.global_speed_limit_bps;

    const settingsToSave: AppSettings = {
      ...localSettings,
      max_network_retries: sanitizedRetries,
      global_speed_limit_bps: sanitizedSpeedLimit,
    };

    setSaving(true);
    try {
      const savedRes = await coreClient.dispatch('update_settings', settingsToSave);
      const resolved =
        savedRes && typeof savedRes === 'object' && 'theme' in savedRes
          ? (savedRes as AppSettings)
          : settingsToSave;
      syncSavedSettings(resolved);
      setSaved(true);
      if (saveCloseTimerRef.current !== null) {
        clearTimeout(saveCloseTimerRef.current);
      }
      saveCloseTimerRef.current = setTimeout(() => {
        saveCloseTimerRef.current = null;
        setSaved(false);
        setSettingsOpen(false);
      }, 500);
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      showErrorToast(msg || 'Failed to save settings.', 'Settings Error');
    } finally {
      setSaving(false);
    }
  };

  const handleCheckUpdate = async () => {
    setCheckingUpdate(true);
    setUpdateCheckResult(null);
    try {
      const res = await coreClient.dispatch('check_weekly_release');
      if (res.update_available) {
        setUpdateCheckResult({
          text: `Update available: v${res.latest_version}`,
          releaseUrl: res.release_url || undefined,
        });
      } else {
        setUpdateCheckResult({ text: `You are on the latest release (v${APP_VERSION}).` });
      }
    } catch {
      setUpdateCheckResult({ text: 'Check skipped (offline mode).' });
    } finally {
      setCheckingUpdate(false);
    }
  };

  const navItems = [
    {
      id: 'general',
      label: 'General',
      icon: HardDrive,
      keywords: [
        'folder',
        'directory',
        'temp',
        'temporary',
        'clipboard',
        'tray',
        'minimized',
        'startup',
        'sleep',
        'queue',
        'post',
        'shutdown',
        'hibernate',
        'power',
      ],
    },
    {
      id: 'connection',
      label: 'Connection',
      icon: Network,
      keywords: [
        'segments',
        'connections',
        'speed',
        'limit',
        'limiter',
        'retries',
        'network',
        'bandwidth',
        'throttle',
      ],
    },
    {
      id: 'appearance',
      label: 'Appearance',
      icon: Palette,
      keywords: ['theme', 'dark', 'light', 'system', 'density', 'compact', 'motion', 'reduce', 'animation', 'ui'],
    },
    {
      id: 'browser',
      label: 'Browser Integration',
      icon: Globe,
      keywords: ['firefox', 'extension', 'amo', 'addons', 'native', 'host', 'capture', 'auto', 'browser'],
    },
    {
      id: 'media',
      label: 'Media Tools',
      icon: Film,
      keywords: ['yt-dlp', 'ytdlp', 'ffmpeg', 'video', 'audio', 'sidecar', 'youtube', 'binary', 'media'],
    },
    {
      id: 'notifications',
      label: 'Notifications',
      icon: Bell,
      keywords: ['sound', 'toast', 'complete', 'alert', 'notification', 'antivirus', 'defender', 'scan', 'mpcmdrun'],
    },
    {
      id: 'advanced',
      label: 'Advanced',
      icon: Shield,
      keywords: [
        'conflict',
        'duplicate',
        'rename',
        'overwrite',
        'skip',
        'ask',
        'policy',
        'motw',
        'mark of the web',
        'zone.identifier',
        'integrity',
        'security',
        'smartscreen',
      ],
    },
    {
      id: 'about',
      label: 'About',
      icon: Info,
      keywords: ['version', 'update', 'release', 'fluxa', 'about'],
    },
  ] as const;

  const trimmedQuery = searchQuery.trim().toLowerCase();
  const filteredNavItems = trimmedQuery
    ? navItems.filter(
        (item) =>
          item.label.toLowerCase().includes(trimmedQuery) ||
          item.keywords.some((kw) => kw.includes(trimmedQuery))
      )
    : navItems;

  const handleSearchChange = (value: string) => {
    setSearchQuery(value);
    const q = value.trim().toLowerCase();
    if (!q) return;
    const matches = navItems.filter(
      (item) =>
        item.label.toLowerCase().includes(q) ||
        item.keywords.some((kw) => kw.includes(q))
    );
    if (matches.length > 0 && !matches.some((m) => m.id === activeSection)) {
      setActiveSection(matches[0].id);
    }
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center p-4 bg-base/60 backdrop-blur-sm select-none animate-in fade-in duration-150">
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby="settings-modal-title"
        data-testid="settings-modal"
        className="glass-panel w-full max-w-2xl h-[580px] max-h-[90vh] rounded-card shadow-glass border border-border flex flex-col overflow-hidden animate-in zoom-in-95 duration-150"
      >
        {/* Header */}
        <div className="h-12 border-b border-border bg-surface px-4 flex items-center justify-between shrink-0">
          <div className="flex items-center gap-2">
            <div className="p-1 rounded-control bg-accent-primary/10 text-accent-primary">
              <SettingsIcon className="w-4 h-4" />
            </div>
            <h2 id="settings-modal-title" className="text-sm font-semibold text-content-primary">
              Fluxa Settings
            </h2>
          </div>

          <button
            type="button"
            aria-label="Close Settings"
            onClick={() => setSettingsOpen(false)}
            className="text-content-muted hover:text-content-primary p-1 rounded-control transition-colors"
          >
            <X className="w-4 h-4" />
          </button>
        </div>

        {/* Content split */}
        <div className="flex-1 flex overflow-hidden">
          {/* Navigation Sidebar */}
          <div className="w-48 border-r border-border bg-surface/50 p-2 flex flex-col gap-1 shrink-0 overflow-y-auto">
            {/* Search inside settings */}
            <div className="relative mb-2">
              <Search className="w-3.5 h-3.5 absolute left-2.5 top-2.5 text-content-muted pointer-events-none" />
              <input
                type="text"
                aria-label="Search settings"
                value={searchQuery}
                onChange={(e) => handleSearchChange(e.target.value)}
                placeholder="Search settings..."
                className="w-full glass-input text-xs pl-8 pr-7 h-8 rounded-control"
              />
              {searchQuery && (
                <button
                  type="button"
                  aria-label="Clear settings search"
                  onClick={() => setSearchQuery('')}
                  className="absolute right-2 top-2 text-content-muted hover:text-content-primary"
                >
                  <X className="w-3.5 h-3.5" />
                </button>
              )}
            </div>

            {filteredNavItems.length === 0 ? (
              <div className="px-3 py-4 text-xs text-content-muted text-center">
                No matching settings
              </div>
            ) : (
              filteredNavItems.map((item) => {
                const Icon = item.icon;
                const active = activeSection === item.id;
                return (
                  <button
                    key={item.id}
                    onClick={() => setActiveSection(item.id)}
                    className={`w-full flex items-center gap-2.5 px-3 py-2 rounded-control text-xs font-medium transition-colors text-left ${
                      active
                        ? 'bg-accent-primary/15 text-accent-primary'
                        : 'text-content-secondary hover:text-content-primary hover:bg-surface-hover'
                    }`}
                  >
                    <Icon className="w-4 h-4" />
                    <span>{item.label}</span>
                  </button>
                );
              })
            )}
          </div>

          {/* Section Panel */}
          <div className="flex-1 overflow-y-auto p-5 text-xs space-y-5">
            {/* General Section */}
            {activeSection === 'general' && (
              <div className="space-y-4">
                <h3 className="text-xs font-bold uppercase tracking-wider text-content-muted">
                  General Preferences
                </h3>

                <div>
                  <label htmlFor="settings-default-dir" className="block text-content-secondary font-medium mb-1">
                    Default Download Folder
                  </label>
                  <div className="flex gap-2">
                    <input
                      id="settings-default-dir"
                      type="text"
                      value={localSettings.default_download_dir}
                      onChange={(e) => setLocalSettings({ ...localSettings, default_download_dir: e.target.value })}
                      className="flex-1 glass-input text-xs font-mono"
                    />
                    <button
                      type="button"
                      onClick={handlePickDirectory}
                      aria-label="Browse default download folder"
                      title="Browse default download folder"
                      className="glass-btn h-9 w-9 p-0 shrink-0 text-content-secondary hover:text-content-primary"
                    >
                      <FolderOpen className="w-4 h-4" />
                    </button>
                  </div>
                </div>

                <div>
                  <label htmlFor="settings-temp-dir" className="block text-content-secondary font-medium mb-1">
                    Temporary / Incomplete Downloads Folder
                  </label>
                  <div className="flex gap-2">
                    <input
                      id="settings-temp-dir"
                      type="text"
                      placeholder="Default (%APPDATA%\Fluxa\temp)"
                      value={localSettings.temp_dir || ''}
                      onChange={(e) => setLocalSettings({ ...localSettings, temp_dir: e.target.value })}
                      className="flex-1 glass-input text-xs font-mono"
                      aria-label="Temporary / Incomplete Downloads Folder"
                    />
                    <button
                      type="button"
                      onClick={handlePickTempDirectory}
                      aria-label="Browse temporary folder"
                      className="glass-btn h-9 w-9 p-0 shrink-0 text-content-secondary hover:text-content-primary"
                      title="Browse temporary folder"
                    >
                      <FolderOpen className="w-4 h-4" />
                    </button>
                  </div>
                  <p className="text-[11px] text-content-muted mt-1">
                    Incomplete (.fluxa-part) and segment files are stored here and moved to destination on completion.
                  </p>
                </div>

                <div className="space-y-2.5 pt-2 border-t border-border">
                  <label className="flex items-center gap-2 cursor-pointer">
                    <input
                      type="checkbox"
                      checked={localSettings.close_to_tray}
                      onChange={(e) => setLocalSettings({ ...localSettings, close_to_tray: e.target.checked })}
                      className="accent-accent-primary rounded"
                    />
                    <span className="text-content-primary">Minimize to system tray when window is closed</span>
                  </label>

                  <label className="flex items-center gap-2 cursor-pointer">
                    <input
                      type="checkbox"
                      checked={localSettings.start_minimized}
                      onChange={(e) => setLocalSettings({ ...localSettings, start_minimized: e.target.checked })}
                      className="accent-accent-primary rounded"
                    />
                    <span className="text-content-primary">Start minimized on system login</span>
                  </label>

                  <label className="flex items-center gap-2 cursor-pointer">
                    <input
                      type="checkbox"
                      checked={localSettings.prevent_sleep_while_downloading}
                      onChange={(e) => setLocalSettings({ ...localSettings, prevent_sleep_while_downloading: e.target.checked })}
                      className="accent-accent-primary rounded"
                    />
                    <span className="text-content-primary">Prevent Windows from going to sleep during active downloads</span>
                  </label>

                  <label className="flex items-center gap-2 cursor-pointer">
                    <input
                      type="checkbox"
                      checked={localSettings.clipboard_monitor}
                      onChange={(e) => setLocalSettings({ ...localSettings, clipboard_monitor: e.target.checked })}
                      className="accent-accent-primary rounded"
                    />
                    <span className="text-content-primary">Monitor clipboard for downloadable URLs</span>
                  </label>
                </div>

                {/* Default Queue & Default Post-Queue Action */}
                <div className="grid grid-cols-1 sm:grid-cols-2 gap-3 pt-2 border-t border-border">
                  <div>
                    <label htmlFor="settings-default-queue" className="block text-content-secondary font-medium mb-1">
                      Default Queue
                    </label>
                    <select
                      id="settings-default-queue"
                      data-testid="settings-default-queue"
                      value={localSettings.default_queue_id || 'main'}
                      onChange={(e) => setLocalSettings({ ...localSettings, default_queue_id: e.target.value })}
                      className="w-full glass-input text-xs bg-surface text-content-primary"
                    >
                      {queues.map((q) => (
                        <option key={q.id} value={q.id} className="bg-base text-content-primary">
                          {q.name}
                        </option>
                      ))}
                    </select>
                    <span className="text-[10px] text-content-muted">Target queue for incoming downloads.</span>
                  </div>

                  <div>
                    <label htmlFor="settings-default-post-action" className="block text-content-secondary font-medium mb-1">
                      Default Post-Queue Action
                    </label>
                    <select
                      id="settings-default-post-action"
                      data-testid="settings-default-post-action"
                      value={localSettings.default_post_queue_action?.type || 'none'}
                      onChange={(e) =>
                        setLocalSettings({
                          ...localSettings,
                          default_post_queue_action: { type: e.target.value as any },
                        })
                      }
                      className="w-full glass-input text-xs bg-surface text-content-primary"
                    >
                      <option value="none" className="bg-base text-content-primary">None (Keep running)</option>
                      <option value="exit_app" className="bg-base text-content-primary">Exit Fluxa</option>
                      <option value="sleep" className="bg-base text-content-primary">Sleep PC</option>
                      <option value="hibernate" className="bg-base text-content-primary">Hibernate PC</option>
                      <option value="shutdown" className="bg-base text-content-primary">Shut down PC</option>
                    </select>
                    <span className="text-[10px] text-content-muted">Default power action for new queue schedules.</span>
                  </div>
                </div>
              </div>
            )}

            {/* Connection Section */}
            {activeSection === 'connection' && (
              <div className="space-y-4">
                <h3 className="text-xs font-bold uppercase tracking-wider text-content-muted">
                  Connection & Acceleration
                </h3>

                <div>
                  <div className="flex justify-between mb-1">
                    <label htmlFor="settings-default-conns" className="text-content-secondary font-medium">
                      Default connections per download
                    </label>
                    <span className="font-mono text-accent-primary font-bold">{localSettings.default_connections}</span>
                  </div>
                  <input
                    id="settings-default-conns"
                    type="range"
                    min="1"
                    max="32"
                    value={localSettings.default_connections}
                    onChange={(e) => setLocalSettings({ ...localSettings, default_connections: parseInt(e.target.value, 10) })}
                    className="w-full accent-accent-primary"
                  />
                  <span className="text-[10px] text-content-muted">IDM defaults to 8 connections. Up to 32 connections for gigabit links.</span>
                </div>

                <div>
                  <div className="flex justify-between mb-1">
                    <label htmlFor="settings-max-global-conns" className="text-content-secondary font-medium">
                      Global max simultaneous connections
                    </label>
                    <span className="font-mono text-accent-primary font-bold">{localSettings.max_global_connections}</span>
                  </div>
                  <input
                    id="settings-max-global-conns"
                    type="range"
                    min="4"
                    max="128"
                    value={localSettings.max_global_connections}
                    onChange={(e) => setLocalSettings({ ...localSettings, max_global_connections: parseInt(e.target.value, 10) })}
                    className="w-full accent-accent-primary"
                  />
                </div>

                <div className="pt-2 border-t border-border">
                  <div className="flex justify-between items-center mb-1">
                    <label htmlFor="network-retries-input" className="text-content-secondary font-medium">
                      Network retries
                    </label>
                    <span className="font-mono text-accent-primary font-bold">
                      {localSettings.max_network_retries}
                    </span>
                  </div>
                  <input
                    id="network-retries-input"
                    aria-label="Network retries"
                    type="number"
                    min={0}
                    max={20}
                    step={1}
                    value={localSettings.max_network_retries}
                    onChange={(e) => {
                      const val = parseInt(e.target.value, 10);
                      if (isNaN(val)) {
                        setLocalSettings({ ...localSettings, max_network_retries: 0 });
                        return;
                      }
                      const clamped = Math.max(0, Math.min(20, Math.floor(val)));
                      setLocalSettings({ ...localSettings, max_network_retries: clamped });
                    }}
                    className="glass-input text-xs w-32 font-mono"
                  />
                  <p className="text-[10px] text-content-muted mt-1">
                    Automatic retries for temporary network errors (DNS, connection reset, timeouts, 429/5xx). Waits 1s, 2s, 4s... up to 30s between attempts. Changes also apply to downloads currently retrying.
                  </p>
                </div>

                <div className="pt-2 border-t border-border space-y-2.5">
                  <label className="flex items-center gap-2 cursor-pointer">
                    <input
                      type="checkbox"
                      checked={localSettings.speed_limiter_enabled}
                      onChange={(e) => setLocalSettings({ ...localSettings, speed_limiter_enabled: e.target.checked })}
                      className="accent-accent-primary rounded"
                    />
                    <span className="text-content-primary">Enable Token-Bucket Speed Limiter</span>
                  </label>

                  {localSettings.speed_limiter_enabled && (
                    <div className="pl-6">
                      <label htmlFor="settings-speed-limit" className="block text-content-muted text-[11px] mb-1">
                        Speed Limit (bytes per second, min 1024)
                      </label>
                      <input
                        id="settings-speed-limit"
                        type="number"
                        min={1024}
                        step={1024}
                        value={localSettings.global_speed_limit_bps || 10_000_000}
                        onChange={(e) => {
                          const parsed = parseInt(e.target.value, 10);
                          setLocalSettings({
                            ...localSettings,
                            global_speed_limit_bps: Number.isNaN(parsed) ? 1024 : Math.max(1024, parsed),
                          });
                        }}
                        className="glass-input text-xs w-48 font-mono"
                      />
                    </div>
                  )}
                </div>
              </div>
            )}

            {/* Appearance Section */}
            {activeSection === 'appearance' && (
              <div className="space-y-4">
                <h3 className="text-xs font-bold uppercase tracking-wider text-content-muted">
                  Appearance & Design
                </h3>

                <div>
                  <label className="block text-content-secondary font-medium mb-1.5">Theme Mode</label>
                  <div className="grid grid-cols-3 gap-2">
                    {(['dark', 'light', 'system'] as ThemeMode[]).map((mode) => (
                      <button
                        key={mode}
                        type="button"
                        onClick={() => setLocalSettings({ ...localSettings, theme: mode })}
                        className={`px-3 py-2 rounded-control text-xs font-medium border text-center capitalize transition-all ${
                          localSettings.theme === mode
                            ? 'border-accent-primary bg-accent-primary/15 text-accent-primary'
                            : 'border-border text-content-muted hover:text-content-primary'
                        }`}
                      >
                        {mode}
                      </button>
                    ))}
                  </div>
                </div>

                <div className="space-y-2.5 pt-2 border-t border-border">
                  <label className="flex items-center gap-2 cursor-pointer">
                    <input
                      type="checkbox"
                      checked={localSettings.compact_density}
                      onChange={(e) => setLocalSettings({ ...localSettings, compact_density: e.target.checked })}
                      className="accent-accent-primary rounded"
                    />
                    <span className="text-content-primary">Use Compact IDM Row Density</span>
                  </label>

                  <label className="flex items-center gap-2 cursor-pointer">
                    <input
                      type="checkbox"
                      checked={localSettings.reduce_motion}
                      onChange={(e) => setLocalSettings({ ...localSettings, reduce_motion: e.target.checked })}
                      className="accent-accent-primary rounded"
                    />
                    <span className="text-content-primary">Reduce animations and motion</span>
                  </label>
                </div>
              </div>
            )}

            {/* Browser Integration Section */}
            {activeSection === 'browser' && (
              <div className="space-y-4">
                <div>
                  <h3 className="text-xs font-bold uppercase tracking-wider text-content-muted">
                    Browser Integration (Firefox, Chrome, Edge, Brave, Opera &amp; Vivaldi)
                  </h3>
                  <p className="text-xs text-content-secondary mt-1">
                    Connect Firefox/Gecko and Chromium browsers to Fluxa for automatic download capture, context menus, and stream sniffing via Native Messaging.
                  </p>
                </div>

                <div className="glass-card p-4 space-y-3">
                  <div className="flex items-center justify-between">
                    <div>
                      <h4 className="text-xs font-semibold text-content-primary">Native Messaging Bridge</h4>
                      <p className="text-[11px] text-content-muted font-mono mt-0.5">com.fluxa.host</p>
                    </div>
                    <span
                      className={`px-2 py-0.5 text-[11px] font-semibold rounded-full ${
                        nativeHostStatus?.valid
                          ? 'bg-emerald-500/20 text-emerald-400 border border-emerald-500/30'
                          : 'bg-amber-500/20 text-amber-400 border border-amber-500/30'
                      }`}
                    >
                      {nativeHostStatus?.valid ? 'Installed & Registered' : 'Not Registered / Missing'}
                    </span>
                  </div>

                  <div className="space-y-2 pt-2 border-t border-border text-xs">
                    <div>
                      <span className="text-content-muted block mb-0.5">Host Binary:</span>
                      <span className="font-mono text-[11px] text-content-secondary break-all bg-surface/50 p-1.5 rounded block border border-border">
                        {nativeHostStatus?.host_exe_path || 'Not detected'}
                      </span>
                    </div>

                    <div>
                      <span className="text-content-muted block mb-0.5">Firefox / Gecko Manifest JSON:</span>
                      <span className="font-mono text-[11px] text-content-secondary break-all bg-surface/50 p-1.5 rounded block border border-border">
                        {nativeHostStatus?.manifest_path || 'Not detected'}
                      </span>
                    </div>

                    {nativeHostStatus?.chromium_manifest_path && (
                      <div>
                        <span className="text-content-muted block mb-0.5">Chromium (Chrome / Edge / Brave / Opera / Vivaldi) Manifest JSON:</span>
                        <span className="font-mono text-[11px] text-content-secondary break-all bg-surface/50 p-1.5 rounded block border border-border">
                          {nativeHostStatus.chromium_manifest_path}
                        </span>
                      </div>
                    )}

                    <div className="flex flex-wrap gap-4 pt-1 text-[11px] text-content-secondary">
                      <span>
                        Firefox / Gecko:{' '}
                        <strong className={nativeHostStatus?.registered ? 'text-emerald-400' : 'text-amber-400'}>
                          {nativeHostStatus?.registered ? 'Registered' : 'Not Registered'}
                        </strong>
                      </span>
                      <span>
                        Chrome / Edge / Brave / Opera / Vivaldi:{' '}
                        <strong className={nativeHostStatus?.chromium_registered ? 'text-emerald-400' : 'text-amber-400'}>
                          {nativeHostStatus?.chromium_registered ? 'Registered' : 'Not Registered'}
                        </strong>
                      </span>
                      <span>
                        Binary exists:{' '}
                        <strong className={nativeHostStatus?.host_exists ? 'text-emerald-400' : 'text-amber-400'}>
                          {nativeHostStatus?.host_exists ? 'Yes' : 'No'}
                        </strong>
                      </span>
                    </div>
                  </div>

                  {hostActionMessage && (
                    <div className="text-[11px] p-2 rounded bg-surface/70 border border-border text-content-primary">
                      {hostActionMessage}
                    </div>
                  )}

                  <div className="pt-2 flex gap-2">
                    <button
                      type="button"
                      onClick={async () => {
                        setInstallingHost(true);
                        setHostActionMessage(null);
                        try {
                          const res = await coreClient.dispatch('install_firefox_native_host');
                          setNativeHostStatus(res);
                          setHostActionMessage('Native Messaging Bridge installed and registered for Firefox, LibreWolf, Chrome, Edge, Brave, Opera, and Vivaldi.');
                        } catch (err: any) {
                          setHostActionMessage(`Installation error: ${err?.message || err}`);
                        } finally {
                          setInstallingHost(false);
                        }
                      }}
                      disabled={installingHost}
                      className="gradient-btn h-8 px-4 text-xs font-semibold rounded-control inline-flex items-center gap-1.5"
                    >
                      {installingHost ? 'Installing...' : 'Install / Repair Bridge'}
                    </button>
                  </div>
                </div>

                <div className="glass-card p-4 space-y-3">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div>
                      <h4 className="text-xs font-semibold text-content-primary">Firefox &amp; Gecko Browsers (MV2)</h4>
                      <p className="text-[11px] text-content-secondary mt-0.5">
                        Firefox, Firefox 115 ESR (Win7/8.1), LibreWolf, Waterfox, Floorp &amp; Zen &mdash; install the signed add-on from Mozilla Add-ons.
                      </p>
                    </div>
                    <button
                      type="button"
                      onClick={() => window.open(FIREFOX_AMO_URL, '_blank', 'noopener,noreferrer')}
                      className="gradient-btn h-8 px-4 text-xs font-semibold rounded-control inline-flex items-center gap-1.5 shrink-0"
                    >
                      <ExternalLink className="w-3.5 h-3.5" aria-hidden="true" />
                      <span>Install Firefox Extension (AMO)</span>
                    </button>
                  </div>

                  <div className="pt-2 border-t border-border space-y-2">
                    <p className="text-[11px] font-medium text-content-muted">
                      Manual / Developer Load (Temporary Add-on)
                    </p>
                    <ol className="text-xs text-content-secondary space-y-1.5 list-decimal list-inside">
                      <li>
                        In Firefox, open a new tab and navigate to <code className="font-mono text-accent-primary bg-surface/80 px-1 py-0.5 rounded">about:debugging</code>
                      </li>
                      <li>Click <strong>"This Firefox"</strong> in the left sidebar.</li>
                      <li>Click <strong>"Load Temporary Add-on..."</strong> button.</li>
                      <li>Select the <code className="font-mono text-content-primary">manifest.json</code> inside the <code className="font-mono text-content-primary">extension/firefox/</code> folder.</li>
                    </ol>
                  </div>
                </div>

                <div className="glass-card p-4 space-y-3">
                  <div>
                    <h4 className="text-xs font-semibold text-content-primary">
                      Chrome, Edge, Brave, Opera, Vivaldi &amp; Chromium (MV3)
                    </h4>
                    <p className="text-[11px] text-content-secondary mt-0.5">
                      Download <code className="font-mono text-content-primary">fluxa-chromium-ext-*.zip</code> from GitHub Releases (or use <code className="font-mono text-content-primary">extension/chromium/</code>) &mdash; connects automatically via deterministic Extension ID:
                    </p>
                    <p className="font-mono text-[11px] text-accent-primary bg-surface/60 px-2 py-1 rounded border border-border mt-1.5 inline-block select-all">
                      {nativeHostStatus?.chromium_extension_id || CHROMIUM_EXTENSION_ID}
                    </p>
                  </div>

                  <ol className="text-xs text-content-secondary space-y-1.5 list-decimal list-inside pt-1 border-t border-border">
                    <li>
                      Open <code className="font-mono text-accent-primary bg-surface/80 px-1 py-0.5 rounded">chrome://extensions</code> (or <code className="font-mono text-accent-primary bg-surface/80 px-1 py-0.5 rounded">edge://extensions</code>, <code className="font-mono text-accent-primary bg-surface/80 px-1 py-0.5 rounded">brave://extensions</code>, <code className="font-mono text-accent-primary bg-surface/80 px-1 py-0.5 rounded">opera://extensions</code>, <code className="font-mono text-accent-primary bg-surface/80 px-1 py-0.5 rounded">vivaldi://extensions</code>).
                    </li>
                    <li>Enable <strong>Developer mode</strong> in the top corner.</li>
                    <li>Click <strong>Load unpacked</strong> and select the extracted <code className="font-mono text-content-primary">fluxa-chromium-ext</code> folder.</li>
                  </ol>

                  <div className="pt-2 border-t border-border space-y-1.5">
                    <label htmlFor="extra-chromium-ids" className="block text-[11px] font-medium text-content-muted">
                      Additional Store / Custom Chromium Extension IDs (optional, comma-separated)
                    </label>
                    <div className="flex gap-2">
                      <input
                        id="extra-chromium-ids"
                        type="text"
                        value={extraChromiumIdsInput}
                        onChange={(e) => setExtraChromiumIdsInput(e.target.value)}
                        placeholder="32-char a-p ID (e.g. Chrome Web Store / Edge Add-ons ID)"
                        className="flex-1 glass-input text-xs font-mono"
                      />
                      <button
                        type="button"
                        disabled={savingExtraChromiumIds}
                        onClick={async () => {
                          setSavingExtraChromiumIds(true);
                          setHostActionMessage(null);
                          try {
                            const ids = extraChromiumIdsInput
                              .split(/[,\s]+/)
                              .map((s) => s.trim().toLowerCase())
                              .filter(Boolean);
                            const res = await coreClient.dispatch('set_extra_chromium_extension_ids', { ids });
                            setNativeHostStatus(res);
                            setHostActionMessage('Updated authorized Chromium extension IDs and refreshed native messaging manifests.');
                          } catch (err: any) {
                            setHostActionMessage(`Chromium ID error: ${err?.message || err}`);
                          } finally {
                            setSavingExtraChromiumIds(false);
                          }
                        }}
                        className="glass-btn h-8 px-3 text-xs font-medium text-content-primary shrink-0"
                      >
                        {savingExtraChromiumIds ? 'Saving...' : 'Authorize IDs'}
                      </button>
                    </div>
                  </div>
                </div>
              </div>
            )}

            {/* Media Tools Section */}
            {activeSection === 'media' && (
              <div className="space-y-4">
                <div className="flex items-center justify-between">
                  <h3 className="text-xs font-bold uppercase tracking-wider text-content-muted">
                    Media Tools (yt-dlp & ffmpeg)
                  </h3>
                  <button
                    type="button"
                    onClick={handleRefreshSidecars}
                    disabled={refreshingSidecars}
                    className="glass-btn h-7 px-2.5 text-[11px] text-content-secondary hover:text-content-primary"
                  >
                    <span>{refreshingSidecars ? 'Checking...' : 'Check Status'}</span>
                  </button>
                </div>

                <p className="text-xs text-content-secondary">
                  Fluxa integrates with yt-dlp and ffmpeg for high-quality video downloads, stream selection, and automated audio/video merging.
                </p>

                {/* yt-dlp Card */}
                <div className="glass-card p-4 space-y-3">
                  <div className="flex items-center justify-between">
                    <span className="font-semibold text-content-primary">yt-dlp</span>
                    {sidecarStatus?.yt_dlp?.available ? (
                      <span className="text-[11px] font-medium px-2 py-0.5 rounded-control bg-status-success/15 text-status-success border border-status-success/30 flex items-center gap-1">
                        <Check className="w-3 h-3" /> Found
                      </span>
                    ) : (
                      <span className="text-[11px] font-medium px-2 py-0.5 rounded-control bg-status-error/15 text-status-error border border-status-error/30 flex items-center gap-1">
                        <AlertCircle className="w-3 h-3" /> Not Detected
                      </span>
                    )}
                  </div>

                  {sidecarStatus?.yt_dlp.version && (
                    <div className="text-[11px] text-content-muted">
                      Version: <span className="font-mono text-content-primary">{sidecarStatus.yt_dlp.version}</span>
                    </div>
                  )}

                  {sidecarStatus?.yt_dlp.path && (
                    <div className="text-[11px] text-content-muted">
                      Detected: <span className="font-mono text-content-primary">{sidecarStatus.yt_dlp.path}</span>
                    </div>
                  )}

                  <div>
                    <label htmlFor="custom-ytdlp-path" className="block text-content-secondary font-medium mb-1">
                      Custom yt-dlp Path
                    </label>
                    <input
                      id="custom-ytdlp-path"
                      type="text"
                      value={localSettings.yt_dlp_path || ''}
                      onChange={(e) => setLocalSettings({ ...localSettings, yt_dlp_path: e.target.value || null })}
                      placeholder="Auto-detect (PATH or binaries/)"
                      className="w-full glass-input text-xs font-mono"
                    />
                  </div>
                </div>

                {/* ffmpeg Card */}
                <div className="glass-card p-4 space-y-3">
                  <div className="flex items-center justify-between">
                    <span className="font-semibold text-content-primary">ffmpeg</span>
                    {sidecarStatus?.ffmpeg?.available ? (
                      <span className="text-[11px] font-medium px-2 py-0.5 rounded-control bg-status-success/15 text-status-success border border-status-success/30 flex items-center gap-1">
                        <Check className="w-3 h-3" /> Found
                      </span>
                    ) : (
                      <span className="text-[11px] font-medium px-2 py-0.5 rounded-control bg-status-error/15 text-status-error border border-status-error/30 flex items-center gap-1">
                        <AlertCircle className="w-3 h-3" /> Not Detected
                      </span>
                    )}
                  </div>

                  {sidecarStatus?.ffmpeg.version && (
                    <div className="text-[11px] text-content-muted">
                      Version: <span className="font-mono text-content-primary">{sidecarStatus.ffmpeg.version}</span>
                    </div>
                  )}

                  {sidecarStatus?.ffmpeg.path && (
                    <div className="text-[11px] text-content-muted">
                      Detected: <span className="font-mono text-content-primary">{sidecarStatus.ffmpeg.path}</span>
                    </div>
                  )}

                  <div>
                    <label htmlFor="custom-ffmpeg-path" className="block text-content-secondary font-medium mb-1">
                      Custom ffmpeg Path
                    </label>
                    <input
                      id="custom-ffmpeg-path"
                      type="text"
                      value={localSettings.ffmpeg_path || ''}
                      onChange={(e) => setLocalSettings({ ...localSettings, ffmpeg_path: e.target.value || null })}
                      placeholder="Auto-detect (PATH or binaries/)"
                      className="w-full glass-input text-xs font-mono"
                    />
                  </div>
                </div>
              </div>
            )}

            {/* Notifications & Security */}
            {activeSection === 'notifications' && (
              <div className="space-y-4">
                <h3 className="text-xs font-bold uppercase tracking-wider text-content-muted">
                  Notifications & Antivirus
                </h3>

                <div className="space-y-2.5">
                  <label className="flex items-center gap-2 cursor-pointer">
                    <input
                      type="checkbox"
                      checked={localSettings.toast_on_complete}
                      onChange={(e) => setLocalSettings({ ...localSettings, toast_on_complete: e.target.checked })}
                      className="accent-accent-primary rounded"
                    />
                    <span className="text-content-primary">Show desktop notification toast on download completion</span>
                  </label>

                  <label className="flex items-center gap-2 cursor-pointer">
                    <input
                      type="checkbox"
                      checked={localSettings.sound_on_complete}
                      onChange={(e) => setLocalSettings({ ...localSettings, sound_on_complete: e.target.checked })}
                      className="accent-accent-primary rounded"
                    />
                    <span className="text-content-primary">Play subtle notification sound on completion</span>
                  </label>

                  <label className="flex items-center gap-2 cursor-pointer">
                    <input
                      type="checkbox"
                      checked={localSettings.antivirus_enabled}
                      onChange={(e) => setLocalSettings({ ...localSettings, antivirus_enabled: e.target.checked })}
                      className="accent-accent-primary rounded"
                    />
                    <span className="text-content-primary">Scan completed files with Windows Defender (MpCmdRun)</span>
                  </label>
                </div>
              </div>
            )}

            {/* Advanced Section */}
            {activeSection === 'advanced' && (
              <div className="space-y-4">
                <h3 className="text-xs font-bold uppercase tracking-wider text-content-muted">
                  File Conflict & Integrity
                </h3>

                <div>
                  <label htmlFor="settings-conflict-policy" className="block text-content-secondary font-medium mb-1">
                    Duplicate Filename Conflict Policy
                  </label>
                  <select
                    id="settings-conflict-policy"
                    value={localSettings.conflict_policy}
                    onChange={(e) => setLocalSettings({ ...localSettings, conflict_policy: e.target.value as ConflictPolicy })}
                    className="w-full glass-input text-xs bg-surface text-content-primary"
                  >
                    <option value="rename" className="bg-base text-content-primary">Auto-rename (e.g. file (1).iso)</option>
                    <option value="ask" className="bg-base text-content-primary">Always prompt / ask</option>
                    <option value="overwrite" className="bg-base text-content-primary">Overwrite existing file</option>
                    <option value="skip" className="bg-base text-content-primary">Skip download</option>
                  </select>
                </div>

                <div className="space-y-2.5 pt-2 border-t border-border">
                  <label className="flex items-center gap-2 cursor-pointer">
                    <input
                      type="checkbox"
                      checked={localSettings.write_mark_of_the_web}
                      onChange={(e) => setLocalSettings({ ...localSettings, write_mark_of_the_web: e.target.checked })}
                      className="accent-accent-primary rounded"
                    />
                    <span className="text-content-primary">Attach Windows Mark-of-the-Web (Zone.Identifier)</span>
                  </label>
                </div>
              </div>
            )}

            {/* About Section */}
            {activeSection === 'about' && (
              <div className="space-y-4">
                <div className="glass-card p-4 flex flex-col items-center text-center">
                  <h3 className="text-base font-bold text-gradient">{APP_NAME}</h3>
                  <span className="text-[11px] text-content-muted font-mono mt-0.5">Version {APP_VERSION}</span>
                  <p className="text-xs text-content-secondary mt-2 max-w-sm">
                    A modern, no-registration, fully offline download manager for Windows 11 with dynamic multi-connection segmentation.
                  </p>
                  <div className="flex gap-2 mt-4">
                    <button
                      onClick={handleCheckUpdate}
                      disabled={checkingUpdate}
                      className="glass-btn h-8 px-3 text-xs"
                    >
                      <span>{checkingUpdate ? 'Checking...' : 'Check for Updates'}</span>
                    </button>
                  </div>
                  {updateCheckResult && (
                    <div className="text-[11px] text-accent-secondary mt-2 font-mono flex items-center gap-2">
                      <span>{updateCheckResult.text}</span>
                      {updateCheckResult.releaseUrl && (
                        <a
                          href={updateCheckResult.releaseUrl}
                          target="_blank"
                          rel="noopener noreferrer"
                          className="text-accent-primary underline font-sans font-medium"
                        >
                          Download
                        </a>
                      )}
                    </div>
                  )}
                </div>

                <div className="text-[11px] text-content-muted text-center">
                  Zero telemetry. Zero accounts. Zero ads. Built with Rust + Tauri 2 + React.
                </div>
              </div>
            )}
          </div>
        </div>

        {/* Footer */}
        <div className="h-12 border-t border-border bg-surface px-4 flex items-center justify-end gap-2.5 shrink-0">
          <button
            type="button"
            onClick={() => setSettingsOpen(false)}
            className="glass-btn h-8 px-4 text-xs font-medium text-content-secondary hover:text-content-primary"
          >
            Cancel
          </button>
          <button
            type="button"
            disabled={saving}
            onClick={handleSave}
            className="gradient-btn h-8 px-5 text-xs font-semibold rounded-control disabled:opacity-60"
          >
            {saving ? (
              <span>Saving...</span>
            ) : saved ? (
              <span className="flex items-center gap-1">
                <Check className="w-3.5 h-3.5" />
                <span>Saved</span>
              </span>
            ) : (
              <span>Save Changes</span>
            )}
          </button>
        </div>
      </div>
    </div>
  );
};
