import { Shell } from './components/layout/Shell';
import { DownloadList } from './components/downloads/DownloadList';
import { DetailDrawer } from './components/drawer/DetailDrawer';
import { AddDownloadDialog } from './components/dialogs/AddDownloadDialog';
import { SettingsModal } from './components/settings/SettingsModal';
import { ToastContainer } from './components/toast/ToastContainer';

export default function App() {
  return (
    <Shell>
      <div className="flex-1 flex overflow-hidden relative">
        <DownloadList />
        <DetailDrawer />
      </div>

      <AddDownloadDialog />
      <SettingsModal />
      <ToastContainer />
    </Shell>
  );
}
