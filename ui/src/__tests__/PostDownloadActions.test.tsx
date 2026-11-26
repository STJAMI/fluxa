import { describe, it, expect, beforeEach, vi } from 'vitest';
import { render, screen, fireEvent, waitFor, act } from '@testing-library/react';
import { expandRenameTemplate } from '../lib/renameTemplate';
import { AddDownloadDialog } from '../components/dialogs/AddDownloadDialog';
import { DetailDrawer } from '../components/drawer/DetailDrawer';
import { DownloadRow } from '../components/downloads/DownloadRow';
import { PartialMissingDialog } from '../components/dialogs/PartialMissingDialog';
import { useFluxaStore } from '../store/useFluxaStore';
import { coreClient } from '../lib/coreClient';
import { DownloadItem } from '../lib/types.gen';

describe('expandRenameTemplate', () => {
  it('correctly expands all tokens and sanitizes filename', () => {
    const template = '{category}/{domain}_{name}_{date}.{ext}';
    const result = expandRenameTemplate(
      template,
      'ubuntu-server-24.04.iso',
      'https://releases.ubuntu.com/24.04/ubuntu-server-24.04.iso',
      'linux-isos',
      '2026-11-21'
    );

    // Slashes are replaced with _ during Windows filename sanitization
    expect(result).toBe('linux-isos_releases.ubuntu.com_ubuntu-server-24.04_2026-11-21.iso');
  });

  it('handles files without extension', () => {
    const template = '{name}_backup_{date}';
    const result = expandRenameTemplate(
      template,
      'Dockerfile',
      'https://github.com/org/repo/raw/main/Dockerfile',
      'dev',
      '2026-11-21'
    );
    expect(result).toBe('Dockerfile_backup_2026-11-21');
  });

  it('sanitizes illegal Windows characters and trailing spaces/dots', () => {
    const template = 'test <bad>:name? *star|bar. ';
    const result = expandRenameTemplate(template, 'sample.txt', 'https://example.com/test');
    expect(result).not.toMatch(/[<>:"/\\|?*]/);
    expect(result.endsWith('.')).toBe(false);
    expect(result.endsWith(' ')).toBe(false);
  });
});

describe('AddDownloadDialog Post-Actions', () => {
  beforeEach(() => {
    useFluxaStore.setState({
      addDialogOpen: true,
      settings: {
        ...useFluxaStore.getState().settings,
        default_download_dir: 'C:\\Downloads',
        default_connections: 8,
      },
    });
  });

  it('shows template options and live preview when rename_by_template is selected', () => {
    render(<AddDownloadDialog />);

    const select = screen.getByTestId('add-post-action-select');
    fireEvent.change(select, { target: { value: 'rename_by_template' } });

    expect(screen.getByTestId('rename-template-container')).toBeInTheDocument();
    expect(screen.getByTestId('rename-template-input')).toBeInTheDocument();
    expect(screen.getByTestId('rename-template-preview')).toBeInTheDocument();

    // Click a token chip ({domain})
    const domainTokenBtn = screen.getByTitle('Source website host / domain name');
    fireEvent.click(domainTokenBtn);

    const input = screen.getByTestId('rename-template-input') as HTMLInputElement;
    expect(input.value).toContain('{domain}');
  });

  it('submits add_download request with rename_by_template post-action', async () => {
    const dispatchSpy = vi.spyOn(coreClient, 'dispatch');
    render(<AddDownloadDialog />);

    // Fill in URL
    const urlInput = screen.getByPlaceholderText(/https:\/\/example\.com/i);
    fireEvent.change(urlInput, { target: { value: 'https://example.com/archive.tar.gz' } });

    // Select rename template
    const select = screen.getByTestId('add-post-action-select');
    fireEvent.change(select, { target: { value: 'rename_by_template' } });

    const templateInput = screen.getByTestId('rename-template-input');
    fireEvent.change(templateInput, { target: { value: '{domain}_{name}.{ext}' } });

    // Submit form
    const submitBtn = screen.getByRole('button', { name: /Download Now/i });
    fireEvent.click(submitBtn);

    await waitFor(() => {
      expect(dispatchSpy).toHaveBeenCalledWith(
        'add_download',
        expect.objectContaining({
          post_action: {
            type: 'rename_by_template',
            value: '{domain}_{name}.{ext}',
          },
        })
      );
    });

    dispatchSpy.mockRestore();
  });
});

describe('DetailDrawer Post-Actions', () => {
  const dummyItem: DownloadItem = {
    id: 'test-item-1',
    url: 'https://releases.ubuntu.com/noble/ubuntu-24.04.iso',
    file_name: 'ubuntu-24.04.iso',
    dir: 'C:\\Downloads',
    category_id: 'iso',
    queue_id: 'main',
    status: 'downloading',
    kind: 'https',
    mode: 'segmented',
    size: 5_000_000_000,
    downloaded: 1_000_000_000,
    speed_bps: 10_000_000,
    eta_secs: 400,
    max_connections: 8,
    speed_limit_bps: null,
    created_at: Date.now(),
    completed_at: null,
    error: null,
    segments: [],
    mirrors: [],
    headers: {},
    post_action: { type: 'none' },
    tags: [],
    rating: 0,
    notes: '',
  };

  beforeEach(() => {
    useFluxaStore.setState({
      activeDrawerId: 'test-item-1',
      downloads: { 'test-item-1': dummyItem },
      downloadIds: ['test-item-1'],
    });
  });

  it('renders post-action selector and allows updating to rename_by_template', async () => {
    const dispatchSpy = vi.spyOn(coreClient, 'dispatch');
    render(<DetailDrawer />);

    const select = screen.getByTestId('drawer-post-action-select');
    expect(select).toBeInTheDocument();
    expect(select).toHaveValue('none');

    // Change to rename_by_template
    fireEvent.change(select, { target: { value: 'rename_by_template' } });

    expect(screen.getByTestId('drawer-rename-template-container')).toBeInTheDocument();
    expect(screen.getByTestId('drawer-rename-template-preview')).toBeInTheDocument();

    // Verify template preview is displayed
    const preview = screen.getByTestId('drawer-rename-template-preview');
    expect(preview.textContent).toContain('ubuntu-24.04');

    // Click Apply template button
    const applyBtn = screen.getByTestId('drawer-save-template-btn');
    fireEvent.click(applyBtn);

    await waitFor(() => {
      expect(dispatchSpy).toHaveBeenCalledWith(
        'update_download_meta',
        expect.objectContaining({
          id: 'test-item-1',
          post_action: expect.objectContaining({
            type: 'rename_by_template',
          }),
        })
      );
    });

    dispatchSpy.mockRestore();
  });

  it('clicking Open Folder in DownloadRow and DetailDrawer dispatches core command open_folder', async () => {
    const dispatchSpy = vi.spyOn(coreClient, 'dispatch');

    // 1. DownloadRow Open Folder
    const completedItem: DownloadItem = {
      ...dummyItem,
      status: 'completed',
      dir: 'C:\\Downloads',
      file_name: 'test_file.iso',
    };
    render(
      <DownloadRow
        item={completedItem}
        selected={false}
        compact={false}
        onSelect={vi.fn()}
        onOpenDrawer={vi.fn()}
        onPause={vi.fn()}
        onResume={vi.fn()}
        onRetry={vi.fn()}
        onDelete={vi.fn()}
      />
    );

    const rowFolderBtn = screen.getByTestId('folder-button');
    fireEvent.click(rowFolderBtn);

    expect(dispatchSpy).toHaveBeenCalledWith('open_folder', {
      path: 'C:\\Downloads\\test_file.iso',
      download_id: 'test-item-1',
    });

    // 2. DetailDrawer Open Folder
    render(<DetailDrawer />);
    const drawerFolderBtn = screen.getByTestId('drawer-open-folder-btn');
    fireEvent.click(drawerFolderBtn);

    expect(dispatchSpy).toHaveBeenCalledWith('open_folder', {
      path: 'C:\\Downloads\\ubuntu-24.04.iso',
      download_id: 'test-item-1',
    });

    dispatchSpy.mockRestore();
  });

  it('Post-Action selector is immediately visible on default Overview tab of DetailDrawer without switching tabs', async () => {
    render(<DetailDrawer />);

    // Default tab is Overview (do NOT click tab-meta)
    expect(screen.getByTestId('tab-overview')).toHaveClass('border-accent-primary');

    // Post-Action selector must be immediately visible on Overview tab
    const select = screen.getByTestId('drawer-post-action-select');
    expect(select).toBeInTheDocument();
    expect(select).toHaveValue('none');

    // Changing to rename_by_template reveals template input and preview directly on Overview tab
    fireEvent.change(select, { target: { value: 'rename_by_template' } });

    expect(screen.getByTestId('drawer-rename-template-container')).toBeInTheDocument();
    expect(screen.getByTestId('drawer-rename-template-input')).toBeInTheDocument();
    expect(screen.getByTestId('drawer-rename-template-preview')).toBeInTheDocument();

    const preview = screen.getByTestId('drawer-rename-template-preview');
    expect(preview.textContent).toContain('ubuntu-24.04');
  });

  it('completed download marked with missing file renders File missing badge in DownloadRow and DetailDrawer', () => {
    const missingItem: DownloadItem = {
      ...dummyItem,
      status: 'completed',
      dir: 'C:\\Downloads',
      file_name: 'deleted_file.iso',
      error: 'File not found on disk — it may have been moved or deleted',
    };

    render(
      <DownloadRow
        item={missingItem}
        selected={false}
        compact={false}
        onSelect={vi.fn()}
        onOpenDrawer={vi.fn()}
        onPause={vi.fn()}
        onResume={vi.fn()}
        onRetry={vi.fn()}
        onDelete={vi.fn()}
      />
    );

    const missingBadge = screen.getByTestId('badge-file-missing');
    expect(missingBadge).toBeInTheDocument();
    expect(missingBadge.textContent).toContain('File missing');
    expect(screen.queryByText('Done')).not.toBeInTheDocument();

    // Drawer rendering
    useFluxaStore.setState({
      downloads: { [missingItem.id]: missingItem },
      activeDrawerId: missingItem.id,
    });
    render(<DetailDrawer />);
    const drawerBadge = screen.getByTestId('drawer-status-badge');
    expect(drawerBadge.textContent).toBe('FILE MISSING');
    expect(screen.getByTestId('detail-drawer-error')).toBeInTheDocument();
  });

  it('coreClient.revealInFolder and openFile pass download_id and invoke showErrorToast when failed', async () => {
    const errorToastSpy = vi.spyOn(useFluxaStore.getState(), 'showErrorToast');
    const dispatchSpy = vi.spyOn(coreClient, 'dispatch').mockRejectedValue(new Error('File not found on disk'));

    await expect(coreClient.revealInFolder('C:\\test.iso', 'test-item-1')).rejects.toThrow('File not found on disk');

    expect(dispatchSpy).toHaveBeenCalledWith('open_folder', {
      path: 'C:\\test.iso',
      download_id: 'test-item-1',
    });
    expect(errorToastSpy).toHaveBeenCalledWith('File not found on disk', 'Open Folder Failed');

    await expect(coreClient.openFile('C:\\test.iso', 'test-item-1')).rejects.toThrow('File not found on disk');
    expect(dispatchSpy).toHaveBeenCalledWith('open_file', {
      path: 'C:\\test.iso',
      download_id: 'test-item-1',
    });
    expect(errorToastSpy).toHaveBeenCalledWith('File not found on disk', 'Open File Failed');

    dispatchSpy.mockRestore();
    errorToastSpy.mockRestore();
  });

  it('useFluxaStore never dips downloaded backward on downloading -> paused transition or during pause', async () => {
    await useFluxaStore.getState().init();
    const downloadingItem: DownloadItem = {
      ...dummyItem,
      id: 'test-mono-1',
      status: 'downloading',
      size: 500_000_000,
      downloaded: 428_000_000,
      revision: 1,
    };
    useFluxaStore.setState({
      downloads: { [downloadingItem.id]: downloadingItem },
      downloadIds: [downloadingItem.id],
    });

    // 1. Incoming download_upserted with a lower downloaded value on pause (e.g. 413 MB vs 428 MB)
    const pausedItemWithDip: DownloadItem = {
      ...downloadingItem,
      status: 'paused',
      downloaded: 413_000_000,
      speed_bps: 0,
      revision: 2,
    };
    useFluxaStore.getState().handleCoreEvent({
      event: 'download_upserted',
      payload: pausedItemWithDip,
    });
    const stored = useFluxaStore.getState().downloads['test-mono-1'];
    expect(stored.downloaded).toBe(428_000_000);
    expect(stored.status).toBe('paused');
  });

  it('clicking Delete on a completed download row (including one marked File missing) removes it cleanly without calling openFile/openFolder or showing error toast', async () => {
    const openFileSpy = vi.spyOn(coreClient, 'openFile');
    const openFolderSpy = vi.spyOn(coreClient, 'revealInFolder');
    const errorToastSpy = vi.spyOn(useFluxaStore.getState(), 'showErrorToast');
    const dispatchSpy = vi.spyOn(coreClient, 'dispatch').mockResolvedValue({ ok: true });

    const missingItem: DownloadItem = {
      ...dummyItem,
      id: 'test-del-missing-1',
      status: 'completed',
      dir: 'C:\\Downloads',
      file_name: 'missing.iso',
      error: 'File not found on disk — it may have been moved or deleted',
    };
    useFluxaStore.setState({
      downloads: { [missingItem.id]: missingItem },
      downloadIds: [missingItem.id],
      selectedIds: [missingItem.id],
      activeDrawerId: missingItem.id,
    });

    render(
      <DownloadRow
        item={missingItem}
        selected={true}
        compact={false}
        onSelect={vi.fn()}
        onOpenDrawer={vi.fn()}
        onPause={vi.fn()}
        onResume={vi.fn()}
        onRetry={vi.fn()}
        onDelete={(id, deleteDisk) => useFluxaStore.getState().deleteDownload(id, deleteDisk)}
      />
    );

    const deleteBtn = screen.getByTestId('delete-button');
    fireEvent.click(deleteBtn);

    // Immediate removal from store state without error toast or file open
    expect(useFluxaStore.getState().downloads['test-del-missing-1']).toBeUndefined();
    expect(useFluxaStore.getState().activeDrawerId).toBeNull();
    expect(openFileSpy).not.toHaveBeenCalled();
    expect(openFolderSpy).not.toHaveBeenCalled();
    expect(errorToastSpy).not.toHaveBeenCalled();
    expect(dispatchSpy).toHaveBeenCalledWith('delete_download', {
      id: 'test-del-missing-1',
      delete_file_on_disk: false,
    });

    openFileSpy.mockRestore();
    openFolderSpy.mockRestore();
    errorToastSpy.mockRestore();
    dispatchSpy.mockRestore();
  });
});

describe('Partial Missing Dialog and restart_download', () => {
  it('when resume fails with PARTIAL_FILE_MISSING, PartialMissingDialog opens and clicking Download from Beginning calls restartDownload and resets progress to 0', async () => {
    const dummyItem: DownloadItem = {
      id: 'test-partial-missing-1',
      url: 'https://example.com/test_video.mp4',
      final_url: null,
      mirrors: [],
      file_name: 'test_video.mp4',
      dir: 'C:\\Downloads',
      size: 100_000,
      downloaded: 50_000,
      status: 'paused',
      kind: 'https',
      mode: 'segmented',
      category_id: 'cat-video',
      queue_id: null,
      max_connections: 8,
      speed_limit_bps: null,
      speed_bps: 0,
      eta_secs: null,
      created_at: 1000,
      completed_at: null,
      referer: null,
      user_agent: null,
      headers: {},
      etag: null,
      last_modified: null,
      checksum_algo: null,
      expected_checksum: null,
      computed_checksum: null,
      error: 'PARTIAL_FILE_MISSING: Partial file was deleted from disk. Download again from the beginning?',
      segments: [],
      post_action: { type: 'none' },
      tags: [],
      rating: 0,
      notes: '',
      page_url: null,
      revision: 1,
    };

    useFluxaStore.setState({
      downloads: { [dummyItem.id]: dummyItem },
      downloadIds: [dummyItem.id],
      partialMissingDialog: { isOpen: false, downloadId: null, fileName: '' },
    });

    const dispatchSpy = vi.spyOn(coreClient, 'dispatch').mockResolvedValue({ ok: true } as any);

    render(<PartialMissingDialog />);

    expect(screen.queryByText(/Partial File Missing/i)).not.toBeInTheDocument();

    // Trigger resumeDownload with item that has PARTIAL_FILE_MISSING
    await act(async () => {
      await useFluxaStore.getState().resumeDownload(dummyItem.id);
    });

    // Dialog should now be open
    expect(screen.getByText(/Partial File Missing/i)).toBeInTheDocument();
    expect(
      screen.getByText(/Partial file was deleted from disk\. Do you want to download/i)
    ).toBeInTheDocument();
    expect(screen.getByText('test_video.mp4')).toBeInTheDocument();

    // Click "Download from Beginning"
    const restartBtn = screen.getByRole('button', { name: /Download from Beginning/i });
    await act(async () => {
      fireEvent.click(restartBtn);
    });

    // Check dispatch called with restart_download
    expect(dispatchSpy).toHaveBeenCalledWith('restart_download', { id: dummyItem.id });
    expect(useFluxaStore.getState().partialMissingDialog.isOpen).toBe(false);

    // Verify monotonic floor is bypassed for status === 'queued' && downloaded === 0
    act(() => {
      useFluxaStore.getState().handleCoreEvent({
        event: 'download_upserted',
        payload: {
          ...dummyItem,
          downloaded: 0,
          status: 'queued',
          revision: 2,
        },
      });
    });

    const updated = useFluxaStore.getState().downloads[dummyItem.id];
    expect(updated.downloaded).toBe(0);
    expect(updated.status).toBe('queued');

    dispatchSpy.mockRestore();
  });

  it('PartialMissingDialog closes immediately when pressing Escape on window', () => {
    useFluxaStore.setState({
      partialMissingDialog: {
        isOpen: true,
        downloadId: 'test-esc-partial',
        fileName: 'archive.zip',
      },
    });

    render(<PartialMissingDialog />);
    expect(screen.getByText(/Partial File Missing/i)).toBeInTheDocument();

    act(() => {
      fireEvent.keyDown(window, { key: 'Escape' });
    });

    expect(useFluxaStore.getState().partialMissingDialog.isOpen).toBe(false);
  });
});
