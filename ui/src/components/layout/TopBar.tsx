import React, { useEffect, useRef, useState } from 'react';
import {
  Plus,
  Play,
  Pause,
  Search,
  X,
  Gauge,
  Sun,
  Moon,
  Rows,
  Settings as SettingsIcon,
  ArrowDown,
  Globe,
  BarChart3,
} from 'lucide-react';
import { useFluxaStore, resolveEffectiveTheme } from '../../store/useFluxaStore';
import { formatSpeed } from '../../lib/formatters';

const GlobalSpeedIndicator = React.memo(() => {
  const globalSpeedBps = useFluxaStore((s) => s.globalSpeedBps);
  const activeCount = useFluxaStore((s) => s.activeCount);
  return (
    <div
      className={`flex items-center gap-2 px-3 py-1 rounded-control border border-border bg-surface ${
        activeCount > 0 ? 'text-accent-primary' : 'text-content-muted'
      }`}
      title={`${activeCount} active downloads`}
    >
      <ArrowDown
        className={`w-3.5 h-3.5 ${activeCount > 0 ? 'text-accent-secondary' : 'opacity-50'}`}
      />
      <div className="flex flex-col items-start leading-none">
        <span className="text-[10px] text-content-muted font-sans uppercase tracking-wider">Speed</span>
        <span className="font-mono text-xs font-semibold tabular-nums text-content-primary">
          {formatSpeed(globalSpeedBps)}
        </span>
      </div>
    </div>
  );
});

export const TopBar: React.FC = React.memo(() => {
  const settings = useFluxaStore((s) => s.settings);
  const searchQuery = useFluxaStore((s) => s.searchQuery);
  const setSearchQuery = useFluxaStore((s) => s.setSearchQuery);
  const setAddDialogOpen = useFluxaStore((s) => s.setAddDialogOpen);
  const setSettingsOpen = useFluxaStore((s) => s.setSettingsOpen);
  const setSiteGrabberOpen = useFluxaStore((s) => s.setSiteGrabberOpen);
  const setStatsOpen = useFluxaStore((s) => s.setStatsOpen);
  const pauseAll = useFluxaStore((s) => s.pauseAll);
  const resumeAll = useFluxaStore((s) => s.resumeAll);
  const toggleSpeedLimiter = useFluxaStore((s) => s.toggleSpeedLimiter);
  const theme = useFluxaStore((s) => s.theme);
  const setTheme = useFluxaStore((s) => s.setTheme);
  const compactDensity = useFluxaStore((s) => s.compactDensity);
  const setCompactDensity = useFluxaStore((s) => s.setCompactDensity);

  const searchInputRef = useRef<HTMLInputElement>(null);
  const [effectiveTheme, setEffectiveTheme] = useState<'dark' | 'light'>(() =>
    resolveEffectiveTheme(theme)
  );

  useEffect(() => {
    setEffectiveTheme(resolveEffectiveTheme(theme));
    if (theme !== 'system' || typeof window === 'undefined' || typeof window.matchMedia !== 'function') {
      return;
    }
    const mq = window.matchMedia('(prefers-color-scheme: dark)');
    const onChange = (e: MediaQueryListEvent) => setEffectiveTheme(e.matches ? 'dark' : 'light');
    if (typeof mq.addEventListener === 'function') {
      mq.addEventListener('change', onChange);
      return () => mq.removeEventListener('change', onChange);
    }
    return undefined;
  }, [theme]);

  const toggleTheme = () => {
    setTheme(effectiveTheme === 'dark' ? 'light' : 'dark');
  };

  return (
    <header className="h-14 border-b border-border bg-surface backdrop-blur-glass flex items-center justify-between px-4 select-none shrink-0 z-20">
      {/* Left: Quick Actions */}
      <div className="flex items-center gap-2">
        <button
          type="button"
          onClick={() => setAddDialogOpen(true)}
          className="gradient-btn h-9 px-4 text-xs font-semibold rounded-control flex items-center gap-1.5"
          title="Add new download URL (Ctrl+N)"
        >
          <Plus className="w-4 h-4 stroke-[2.5]" />
          <span>Add URL</span>
        </button>

        <div className="h-5 w-px bg-border mx-1" />

        <button
          type="button"
          onClick={() => resumeAll()}
          className="glass-btn h-9 w-9 p-0 rounded-control text-content-secondary hover:text-content-primary hover:bg-surface-hover"
          title="Resume all downloads"
          aria-label="Resume all downloads"
        >
          <Play className="w-4 h-4 fill-current opacity-80" />
        </button>

        <button
          type="button"
          onClick={() => pauseAll()}
          className="glass-btn h-9 w-9 p-0 rounded-control text-content-secondary hover:text-content-primary hover:bg-surface-hover"
          title="Pause all downloads"
          aria-label="Pause all downloads"
        >
          <Pause className="w-4 h-4 fill-current opacity-80" />
        </button>

        <button
          type="button"
          data-testid="site-grabber-button"
          onClick={() => setSiteGrabberOpen(true)}
          className="glass-btn h-9 w-9 p-0 rounded-control text-content-secondary hover:text-content-primary hover:bg-surface-hover"
          title="Site Grabber"
          aria-label="Site Grabber"
        >
          <Globe className="w-4 h-4" />
        </button>

        <button
          type="button"
          data-testid="stats-button"
          onClick={() => setStatsOpen(true)}
          className="glass-btn h-9 w-9 p-0 rounded-control text-content-secondary hover:text-content-primary hover:bg-surface-hover"
          title="Download Statistics"
          aria-label="Download Statistics"
        >
          <BarChart3 className="w-4 h-4" />
        </button>
      </div>

      {/* Center: Search Bar */}
      <div className="flex-1 max-w-md mx-4">
        <div className="relative flex items-center">
          <Search className="w-4 h-4 absolute left-3 text-content-muted pointer-events-none" />
          <input
            id="fluxa-search-input"
            ref={searchInputRef}
            type="text"
            value={searchQuery}
            onChange={(e) => setSearchQuery(e.target.value)}
            aria-label="Search downloads"
            placeholder="Search downloads by name, tag, site... (Ctrl+F)"
            className="w-full h-9 pl-9 pr-8 text-xs glass-input bg-surface border-border text-content-primary placeholder:text-content-muted rounded-control focus:border-accent-primary"
          />
          {searchQuery && (
            <button
              type="button"
              onClick={() => {
                setSearchQuery('');
                searchInputRef.current?.focus();
              }}
              aria-label="Clear search"
              className="absolute right-2.5 text-content-muted hover:text-content-primary"
            >
              <X className="w-3.5 h-3.5" />
            </button>
          )}
        </div>
      </div>

      {/* Right: Global Speed, Limiter, Controls */}
      <div className="flex items-center gap-2.5">
        {/* Global speed readout */}
        <GlobalSpeedIndicator />

        {/* Speed limiter toggle */}
        <button
          type="button"
          onClick={() => toggleSpeedLimiter()}
          aria-pressed={settings.speed_limiter_enabled}
          aria-label={
            settings.speed_limiter_enabled
              ? 'Limited — Disable global speed limiter'
              : 'Unlimited — Enable global speed limiter'
          }
          className={`flex items-center gap-1.5 px-2.5 py-1.5 text-xs rounded-control border transition-all ${
            settings.speed_limiter_enabled
              ? 'border-status-warning bg-status-warning/10 text-status-warning'
              : 'border-border text-content-secondary hover:text-content-primary hover:bg-surface-hover'
          }`}
          title={
            settings.speed_limiter_enabled
              ? `Speed Limiter Active (${formatSpeed(settings.global_speed_limit_bps)})`
              : 'Speed Limiter Disabled (Click to enable)'
          }
        >
          <Gauge className="w-3.5 h-3.5" />
          <span className="text-[11px] font-medium hidden sm:inline">
            {settings.speed_limiter_enabled ? 'Limited' : 'Unlimited'}
          </span>
        </button>

        <div className="h-5 w-px bg-border mx-0.5" />

        {/* Density toggle */}
        <button
          type="button"
          onClick={() => setCompactDensity(!compactDensity)}
          aria-pressed={compactDensity}
          aria-label={compactDensity ? 'Switch to comfortable density' : 'Switch to compact density'}
          className={`glass-btn h-9 w-9 p-0 rounded-control ${
            compactDensity ? 'text-accent-primary border-accent-primary/40 bg-accent-primary/10' : 'text-content-secondary'
          }`}
          title={compactDensity ? 'Switch to comfortable density' : 'Switch to compact view (IDM density)'}
        >
          <Rows className="w-4 h-4" />
        </button>

        {/* Theme toggle */}
        <button
          type="button"
          onClick={toggleTheme}
          aria-label={`Switch to ${effectiveTheme === 'dark' ? 'light' : 'dark'} theme`}
          className="glass-btn h-9 w-9 p-0 rounded-control text-content-secondary hover:text-content-primary"
          title={`Switch to ${effectiveTheme === 'dark' ? 'light' : 'dark'} theme`}
        >
          {effectiveTheme === 'dark' ? <Sun className="w-4 h-4" /> : <Moon className="w-4 h-4" />}
        </button>

        {/* Settings button */}
        <button
          type="button"
          data-testid="settings-button"
          onClick={() => setSettingsOpen(true)}
          aria-label="Settings"
          className="glass-btn h-9 w-9 p-0 rounded-control text-content-secondary hover:text-content-primary"
          title="Settings (Ctrl+,)"
        >
          <SettingsIcon className="w-4 h-4" />
        </button>
      </div>
    </header>
  );
});
