import { describe, it, expect, beforeEach, vi } from 'vitest';
import { render, screen, fireEvent, waitFor } from '@testing-library/react';
import { SiteGrabberModal } from '../components/dialogs/SiteGrabberModal';
import { AddDownloadDialog } from '../components/dialogs/AddDownloadDialog';
import { DetailDrawer } from '../components/drawer/DetailDrawer';
import { StatsModal } from '../components/stats/StatsModal';
import { SettingsModal } from '../components/settings/SettingsModal';
import { useFluxaStore } from '../store/useFluxaStore';
import { coreClient, setCoreClient } from '../lib/coreClient';
import { MockCoreClient } from '../lib/mockCoreClient';

describe('Phase D3 UI Regression Suites', () => {
  beforeEach(() => {
    setCoreClient(new MockCoreClient());
    vi.restoreAllMocks();
    useFluxaStore.setState({
      siteGrabberOpen: false,
      addDialogOpen: false,
      statsOpen: false,
      settingsOpen: false,
      activeDrawerId: null,
      queues: [
        { id: 'main', name: 'Main Queue', max_parallel: 4 },
        { id: 'night', name: 'Night Queue', max_parallel: 2 },
      ],
      categories: [
        { id: 'other', name: 'Other', extensions: [], default_dir: 'C:\\Downloads', color: '#64748B', domain_rules: [] },
        { id: 'compressed', name: 'Compressed', extensions: ['zip'], default_dir: 'C:\\Downloads', color: '#F59E0B', domain_rules: [] },
      ],
      settings: {
        ...useFluxaStore.getState().settings,
        default_download_dir: 'C:\\Downloads',
        default_queue_id: 'main',
      },
    });
  });

  it('SiteGrabberModal scans a URL, filters & selects candidates, and dispatches add_batch', async () => {
    useFluxaStore.setState({ siteGrabberOpen: true });
    const dispatchSpy = vi.spyOn(coreClient, 'dispatch');

    render(<SiteGrabberModal />);
    expect(screen.getByTestId('site-grabber-modal')).toBeInTheDocument();

    const urlInput = screen.getByLabelText('Start URL');
    fireEvent.change(urlInput, { target: { value: 'https://example.com/releases/' } });
    fireEvent.click(screen.getByTestId('grabber-scan-btn'));

    // Wait for mock candidates to render
    expect(await screen.findByText('fluxa-setup-v2.0.zip')).toBeInTheDocument();
    expect(screen.getByText('demo-walkthrough.mp4')).toBeInTheDocument();

    // Filter down to .zip only
    const filterInput = screen.getByLabelText('Filter discovered files');
    fireEvent.change(filterInput, { target: { value: 'fluxa-setup' } });
    expect(screen.getByText('fluxa-setup-v2.0.zip')).toBeInTheDocument();
    expect(screen.queryByText('demo-walkthrough.mp4')).not.toBeInTheDocument();

    // Select None then Select All visible (only 1 visible -> keeps others selected unless cleared)
    fireEvent.change(filterInput, { target: { value: '' } });
    fireEvent.click(screen.getByText('Select None'));
    expect(screen.getByTestId('grabber-selected-count')).toHaveTextContent('0 /');

    fireEvent.change(filterInput, { target: { value: 'manual-2026.pdf' } });
    fireEvent.click(screen.getByText('Select All'));
    expect(screen.getByTestId('grabber-selected-count')).toHaveTextContent('1 /');

    fireEvent.click(screen.getByTestId('grabber-add-selected-btn'));
    await waitFor(() => {
      expect(dispatchSpy).toHaveBeenCalledWith(
        'add_batch',
        expect.objectContaining({
          requests: expect.arrayContaining([
            expect.objectContaining({
              url: 'https://example.com/docs/manual-2026.pdf',
              file_name: 'manual-2026.pdf',
            }),
          ]),
        })
      );
    });
  });

  it('AddDownloadDialog expands [01-05] batch pattern and imports .ef2/.txt files via import_external_urls', async () => {
    useFluxaStore.setState({ addDialogOpen: true });
    const dispatchSpy = vi.spyOn(coreClient, 'dispatch');

    render(<AddDownloadDialog />);
    fireEvent.click(screen.getByText('Batch Pattern'));

    // 1. Numeric range pattern expansion
    const patternInput = screen.getByTestId('batch-pattern-input');
    fireEvent.change(patternInput, {
      target: { value: 'https://cdn.example.com/part-[01-05].bin' },
    });
    fireEvent.click(screen.getByTestId('batch-expand-btn'));

    expect(await screen.findByTestId('batch-preview-count')).toHaveTextContent('5 items');
    expect(screen.getByText(/part-01\.bin/)).toBeInTheDocument();
    expect(screen.getByText(/part-05\.bin/)).toBeInTheDocument();

    // 2. Import .ef2 file
    const ef2Content = '<\nhttps://files.example.com/a.zip\n>\n<\nhttps://files.example.com/b.zip\n>\n';
    const ef2File = new File([ef2Content], 'queue.ef2', { type: 'text/plain' });
    // Ensure File.prototype.text works cleanly in jsdom
    (ef2File as any).text = async () => ef2Content;

    const fileInput = screen.getByTestId('batch-import-file-input');
    fireEvent.change(fileInput, { target: { files: [ef2File] } });

    expect(await screen.findByTestId('batch-preview-count')).toHaveTextContent('Imported from queue.ef2 (2 items)');
    expect(dispatchSpy).toHaveBeenCalledWith('import_external_urls', {
      format: 'ef2',
      content: ef2Content,
    });

    // Submit batch to selected queue
    fireEvent.change(screen.getByTestId('batch-queue-select'), { target: { value: 'night' } });
    fireEvent.click(screen.getByTestId('batch-submit-btn'));

    await waitFor(() => {
      expect(dispatchSpy).toHaveBeenCalledWith(
        'add_batch',
        expect.objectContaining({
          requests: [
            expect.objectContaining({ url: 'https://files.example.com/a.zip', queue_id: 'night' }),
            expect.objectContaining({ url: 'https://files.example.com/b.zip', queue_id: 'night' }),
          ],
        })
      );
    });
  });

  it('DetailDrawer Checksum Verify card shows Match and Mismatch badges cleanly', async () => {
    const sha256Empty = 'e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855';
    const itemId = 'dl-checksum-ui';
    useFluxaStore.setState({
      activeDrawerId: itemId,
      downloads: {
        [itemId]: {
          id: itemId,
          url: 'https://example.com/archive.zip',
          mirrors: [],
          file_name: 'archive.zip',
          dir: 'C:\\Downloads',
          size: 1024,
          downloaded: 1024,
          status: 'completed',
          kind: 'https',
          mode: 'single',
          category_id: 'compressed',
          max_connections: 1,
          speed_bps: 0,
          created_at: 1000,
          completed_at: 1010,
          headers: {},
          segments: [],
          post_action: { type: 'none' },
          tags: [],
          rating: 0,
          notes: '',
          revision: 1,
        },
      },
      downloadIds: [itemId],
    });

    render(<DetailDrawer />);
    fireEvent.click(screen.getByTestId('tab-checksum'));

    // Match case
    const expectedInput = screen.getByTestId('checksum-expected-input');
    fireEvent.change(expectedInput, { target: { value: sha256Empty } });
    fireEvent.click(screen.getByTestId('checksum-verify-btn'));

    expect(await screen.findByTestId('checksum-match-badge')).toBeInTheDocument();
    expect(screen.queryByTestId('checksum-mismatch-badge')).not.toBeInTheDocument();

    // Mismatch case
    fireEvent.change(expectedInput, { target: { value: 'deadbeef0000' } });
    fireEvent.click(screen.getByTestId('checksum-verify-btn'));

    expect(await screen.findByTestId('checksum-mismatch-badge')).toBeInTheDocument();
    expect(screen.queryByTestId('checksum-match-badge')).not.toBeInTheDocument();
  });

  it('StatsModal renders KPI cards & 7-day chart and SettingsModal search filters sections', async () => {
    // 1. StatsModal
    useFluxaStore.setState({ statsOpen: true, globalSpeedBps: 5_000_000, activeCount: 1 });
    const { unmount } = render(<StatsModal />);

    expect(await screen.findByTestId('stats-modal')).toBeInTheDocument();
    expect(screen.getByTestId('stats-kpi-total-bytes')).toBeInTheDocument();
    expect(screen.getByTestId('stats-kpi-completed')).toBeInTheDocument();
    expect(screen.getByTestId('stats-kpi-today')).toBeInTheDocument();
    expect(screen.getByTestId('stats-kpi-speed')).toBeInTheDocument();
    await waitFor(() => {
      expect(screen.getByTestId('stats-7day-chart').children.length).toBe(7);
    });
    unmount();

    // 2. SettingsModal search
    useFluxaStore.setState({ settingsOpen: true });
    render(<SettingsModal />);
    const searchInput = screen.getByPlaceholderText('Search settings...');
    fireEvent.change(searchInput, { target: { value: 'yt-dlp' } });

    expect(screen.getByRole('button', { name: /Media Tools/i })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /^General$/i })).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /^About$/i })).not.toBeInTheDocument();
    // Wait for async get_sidecar_status effect triggered when auto-switching to Media Tools
    await waitFor(() => {
      expect(screen.getAllByText(/Not Detected/i).length).toBeGreaterThan(0);
    });
  });

  it('SiteGrabberModal Browse button calls coreClient.pickFolder and populates destination folder input', async () => {
    useFluxaStore.setState({ siteGrabberOpen: true });
    const pickSpy = vi.spyOn(coreClient, 'pickFolder').mockResolvedValue('D:\\GrabbedFiles');

    render(<SiteGrabberModal />);
    const browseBtn = screen.getByRole('button', { name: /Browse destination folder/i });
    fireEvent.click(browseBtn);

    await waitFor(() => {
      expect(pickSpy).toHaveBeenCalledWith('C:\\Downloads');
    });
    const dirInput = screen.getByLabelText('Destination folder') as HTMLInputElement;
    await waitFor(() => {
      expect(dirInput.value).toBe('D:\\GrabbedFiles');
    });
  });

  it('DetailDrawer renders all 5 tabs visibly without scrollbar-none clipping', () => {
    const itemId = 'dl-tabs-visible';
    useFluxaStore.setState({
      activeDrawerId: itemId,
      downloads: {
        [itemId]: {
          id: itemId,
          url: 'https://example.com/file.bin',
          mirrors: [],
          file_name: 'file.bin',
          dir: 'C:\\Downloads',
          size: 2048,
          downloaded: 1024,
          status: 'downloading',
          kind: 'https',
          mode: 'single',
          category_id: 'other',
          max_connections: 1,
          speed_bps: 1024,
          created_at: 1000,
          headers: {},
          segments: [],
          post_action: { type: 'none' },
          tags: [],
          rating: 0,
          notes: '',
          revision: 1,
        },
      },
      downloadIds: [itemId],
    });

    render(<DetailDrawer />);
    const tabBar = screen.getByTestId('detail-drawer-tabs');
    expect(tabBar.className).toContain('grid-cols-5');
    expect(tabBar.className).not.toContain('scrollbar-none');
    expect(tabBar.className).not.toContain('overflow-x-auto');

    for (const tid of ['tab-overview', 'tab-segments', 'tab-headers', 'tab-checksum', 'tab-meta']) {
      expect(screen.getByTestId(tid)).toBeVisible();
    }
  });
});
