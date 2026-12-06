import React, { Suspense } from 'react';
import { Loader2, Sparkles, X } from 'lucide-react';
import { Shell } from './components/layout/Shell';
import { DownloadList } from './components/downloads/DownloadList';
import { DownloadListErrorBoundary } from './components/downloads/DownloadListErrorBoundary';
import { DetailDrawer } from './components/drawer/DetailDrawer';
import { AddDownloadDialog } from './components/dialogs/AddDownloadDialog';
import { CountdownDialog } from './components/dialogs/CountdownDialog';
import { PartialMissingDialog } from './components/dialogs/PartialMissingDialog';
import { ConfirmDialog } from './components/dialogs/ConfirmDialog';
import { RefreshLinkDialog } from './components/dialogs/RefreshLinkDialog';
import { ToastContainer } from './components/toast/ToastContainer';
import { useFluxaStore } from './store/useFluxaStore';

const SettingsModal = React.lazy(() =>
  import('./components/settings/SettingsModal').then((m) => ({ default: m.SettingsModal }))
);
const SchedulerModal = React.lazy(() =>
  import('./components/scheduler/SchedulerModal').then((m) => ({ default: m.SchedulerModal }))
);
const SiteGrabberModal = React.lazy(() =>
  import('./components/dialogs/SiteGrabberModal').then((m) => ({ default: m.SiteGrabberModal }))
);
const StatsModal = React.lazy(() =>
  import('./components/stats/StatsModal').then((m) => ({ default: m.StatsModal }))
);

interface ModalErrorBoundaryProps {
  onCloseAll: () => void;
  children: React.ReactNode;
}

interface ModalErrorBoundaryState {
  hasError: boolean;
  errorMessage: string;
}

class ModalErrorBoundary extends React.Component<
  ModalErrorBoundaryProps,
  ModalErrorBoundaryState
> {
  constructor(props: ModalErrorBoundaryProps) {
    super(props);
    this.state = { hasError: false, errorMessage: '' };
  }

  static getDerivedStateFromError(error: Error): ModalErrorBoundaryState {
    return {
      hasError: true,
      errorMessage: error?.message || 'Unexpected error while loading dialog.',
    };
  }

  componentDidCatch(error: Error, info: React.ErrorInfo): void {
    console.error('[ModalErrorBoundary]', error, info.componentStack);
  }

  handleClose = () => {
    this.setState({ hasError: false, errorMessage: '' });
    this.props.onCloseAll();
  };

  handleRetry = () => {
    this.setState({ hasError: false, errorMessage: '' });
  };

  render() {
    if (this.state.hasError) {
      return (
        <div
          role="alertdialog"
          aria-modal="true"
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 backdrop-blur-sm p-4"
        >
          <div className="glass-card bg-surface border border-border rounded-card p-5 max-w-md w-full space-y-3 shadow-2xl">
            <h2 className="text-sm font-semibold text-status-error">
              Dialog failed to load
            </h2>
            <p className="text-xs text-content-secondary">{this.state.errorMessage}</p>
            <div className="flex justify-end gap-2 pt-2">
              <button
                type="button"
                onClick={this.handleClose}
                className="glass-btn h-8 px-3 text-xs text-content-secondary hover:text-content-primary"
              >
                Close
              </button>
              <button
                type="button"
                onClick={this.handleRetry}
                className="gradient-btn h-8 px-3 text-xs font-medium rounded-control"
              >
                Reload
              </button>
            </div>
          </div>
        </div>
      );
    }
    return this.props.children;
  }
}

const ModalSuspenseFallback: React.FC = () => (
  <div
    role="status"
    aria-label="Loading dialog"
    className="fixed inset-0 z-50 flex items-center justify-center bg-black/40 backdrop-blur-[2px]"
  >
    <div className="glass-panel rounded-card px-4 py-3 flex items-center gap-2.5 text-xs text-content-secondary shadow-glass border border-border">
      <Loader2 className="w-4 h-4 animate-spin text-accent-primary" />
      <span>Loading...</span>
    </div>
  </div>
);

export default function App() {
  const settingsOpen = useFluxaStore((s) => s.settingsOpen);
  const schedulerOpen = useFluxaStore((s) => s.schedulerOpen);
  const siteGrabberOpen = useFluxaStore((s) => s.siteGrabberOpen);
  const statsOpen = useFluxaStore((s) => s.statsOpen);
  const setSettingsOpen = useFluxaStore((s) => s.setSettingsOpen);
  const setSchedulerOpen = useFluxaStore((s) => s.setSchedulerOpen);
  const setSiteGrabberOpen = useFluxaStore((s) => s.setSiteGrabberOpen);
  const setStatsOpen = useFluxaStore((s) => s.setStatsOpen);
  const updateNotice = useFluxaStore((s) => s.updateNotice);
  const dismissUpdateNotice = useFluxaStore((s) => s.dismissUpdateNotice);

  const closeAllLazyModals = () => {
    setSettingsOpen(false);
    setSchedulerOpen(false);
    setSiteGrabberOpen(false);
    setStatsOpen(false);
  };

  return (
    <Shell>
      {updateNotice && (
        <div
          role="status"
          data-testid="update-notice-banner"
          className="px-4 py-2 bg-accent-primary/15 border-b border-accent-primary/30 flex items-center justify-between gap-3 text-xs shrink-0"
        >
          <div className="flex items-center gap-2 min-w-0">
            <Sparkles className="w-3.5 h-3.5 text-accent-primary shrink-0" />
            <span className="text-content-primary truncate">
              Fluxa <strong className="font-mono">v{updateNotice.latest_version}</strong> is available.
            </span>
            <a
              href={updateNotice.release_url}
              target="_blank"
              rel="noopener noreferrer"
              className="text-accent-primary hover:underline font-medium shrink-0"
            >
              View Release
            </a>
          </div>
          <button
            type="button"
            onClick={dismissUpdateNotice}
            aria-label="Dismiss update notification"
            className="glass-btn-sm h-6 w-6 p-0 rounded-control text-content-muted hover:text-content-primary shrink-0"
          >
            <X className="w-3.5 h-3.5" />
          </button>
        </div>
      )}

      <div className="flex-1 flex overflow-hidden relative">
        <DownloadListErrorBoundary>
          <DownloadList />
        </DownloadListErrorBoundary>
        <DetailDrawer />
      </div>

      <AddDownloadDialog />
      <ModalErrorBoundary onCloseAll={closeAllLazyModals}>
        <Suspense fallback={<ModalSuspenseFallback />}>
          {settingsOpen && <SettingsModal />}
          {schedulerOpen && <SchedulerModal />}
          {siteGrabberOpen && <SiteGrabberModal />}
          {statsOpen && <StatsModal />}
        </Suspense>
      </ModalErrorBoundary>
      <CountdownDialog />
      <PartialMissingDialog />
      <ConfirmDialog />
      <RefreshLinkDialog />
      <ToastContainer />
    </Shell>
  );
}
