import { Shell } from './components/layout/Shell';
import { DownloadList } from './components/downloads/DownloadList';
import { DownloadListErrorBoundary } from './components/downloads/DownloadListErrorBoundary';
import { DetailDrawer } from './components/drawer/DetailDrawer';
import { AddDownloadDialog } from './components/dialogs/AddDownloadDialog';
import { SettingsModal } from './components/settings/SettingsModal';
import { SchedulerModal } from './components/scheduler/SchedulerModal';
import { SiteGrabberModal } from './components/dialogs/SiteGrabberModal';
import { StatsModal } from './components/stats/StatsModal';
import { CountdownDialog } from './components/dialogs/CountdownDialog';
import { PartialMissingDialog } from './components/dialogs/PartialMissingDialog';
import { ToastContainer } from './components/toast/ToastContainer';

export default function App() {
  return (
    <Shell>
      <div className="flex-1 flex overflow-hidden relative">
        <DownloadListErrorBoundary>
          <DownloadList />
        </DownloadListErrorBoundary>
        <DetailDrawer />
      </div>

      <AddDownloadDialog />
      <SettingsModal />
      <SchedulerModal />
      <SiteGrabberModal />
      <StatsModal />
      <CountdownDialog />
      <PartialMissingDialog />
      <ToastContainer />
    </Shell>
  );
}
