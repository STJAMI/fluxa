import React, { Suspense } from 'react';
import { Shell } from './components/layout/Shell';
import { DownloadList } from './components/downloads/DownloadList';
import { DownloadListErrorBoundary } from './components/downloads/DownloadListErrorBoundary';
import { DetailDrawer } from './components/drawer/DetailDrawer';
import { AddDownloadDialog } from './components/dialogs/AddDownloadDialog';
import { CountdownDialog } from './components/dialogs/CountdownDialog';
import { PartialMissingDialog } from './components/dialogs/PartialMissingDialog';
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

export default function App() {
  const settingsOpen = useFluxaStore((s) => s.settingsOpen);
  const schedulerOpen = useFluxaStore((s) => s.schedulerOpen);
  const siteGrabberOpen = useFluxaStore((s) => s.siteGrabberOpen);
  const statsOpen = useFluxaStore((s) => s.statsOpen);

  return (
    <Shell>
      <div className="flex-1 flex overflow-hidden relative">
        <DownloadListErrorBoundary>
          <DownloadList />
        </DownloadListErrorBoundary>
        <DetailDrawer />
      </div>

      <AddDownloadDialog />
      <Suspense fallback={null}>
        {settingsOpen && <SettingsModal />}
        {schedulerOpen && <SchedulerModal />}
        {siteGrabberOpen && <SiteGrabberModal />}
        {statsOpen && <StatsModal />}
      </Suspense>
      <CountdownDialog />
      <PartialMissingDialog />
      <ToastContainer />
    </Shell>
  );
}
