import { describe, it, expect, beforeEach, vi } from 'vitest';
import { render, screen, fireEvent, waitFor } from '@testing-library/react';
import { AddDownloadDialog } from '../components/dialogs/AddDownloadDialog';
import { useFluxaStore } from '../store/useFluxaStore';
import { coreClient } from '../lib/coreClient';
import { AddDownloadRequest } from '../lib/types.gen';

describe('AddDownloadDialog', () => {
  beforeEach(async () => {
    await useFluxaStore.getState().init();
    useFluxaStore.getState().setAddDialogOpen(true);
  });

  it('renders Single URL and Batch Pattern tabs when open', () => {
    render(<AddDownloadDialog />);
    expect(screen.getByText('Add New Download')).toBeInTheDocument();
    expect(screen.getByText('Single URL')).toBeInTheDocument();
    expect(screen.getByText('Batch Pattern')).toBeInTheDocument();
  });

  it('switches to Batch Pattern tab on click', () => {
    render(<AddDownloadDialog />);
    const batchTab = screen.getByText('Batch Pattern');
    fireEvent.click(batchTab);
    expect(screen.getByText(/Batch Pattern Expression/i)).toBeInTheDocument();
  });

  it('closes dialog when cancel button is clicked', () => {
    render(<AddDownloadDialog />);
    const cancelBtn = screen.getByRole('button', { name: 'Cancel' });
    fireEvent.click(cancelBtn);
    expect(useFluxaStore.getState().addDialogOpen).toBe(false);
  });

  it('prefills from browser capture request but always defaults to start_now regardless of auto_start:false', async () => {
    // Simulate the browser auto-capture sending auto_start:false (open_dialog:true path)
    // The dialog must ALWAYS default startMode to start_now — not inherit add_to_queue from the payload.
    const captureReq: AddDownloadRequest = {
      url: 'https://download.example.com/file.zip',
      file_name: 'file.zip',
      dir: undefined,
      category_id: undefined,
      queue_id: 'main',
      max_connections: 8,
      start_mode: 'add_to_queue',  // <-- capture sends add_to_queue (auto_start: false)
      post_action: { type: 'none' },
      headers: {},
      mirrors: [],
      tags: [],
      notes: '',
    };

    useFluxaStore.setState({
      addDialogOpen: false,
      pendingCaptureRequest: captureReq,
    });

    // Open the dialog with the pending request already set
    useFluxaStore.getState().setAddDialogOpen(true);

    const dispatchSpy = vi.spyOn(coreClient, 'dispatch').mockResolvedValue(undefined as never);

    render(<AddDownloadDialog />);

    // "Start Now" button must be highlighted (selected) — not "Add to Queue"
    const startNowBtn = screen.getByRole('button', { name: 'Start Now' });
    expect(startNowBtn.className).toContain('border-accent-primary');

    // Submit via the form submit button
    const submitBtn = screen.getByRole('button', { name: /Download Now/i });
    fireEvent.click(submitBtn);

    await waitFor(() => {
      expect(dispatchSpy).toHaveBeenCalledWith(
        'add_download',
        expect.objectContaining({ start_mode: 'start_now' })
      );
    });

    dispatchSpy.mockRestore();
  });

  it('renders video quality picker card on YouTube URL and submits chosen format', async () => {
    const mockProbeResult = {
      title: 'Sample Video 4K',
      uploader: 'Blender Official',
      duration_secs: 180,
      thumbnail_url: 'https://example.com/thumb.jpg',
      webpage_url: 'https://www.youtube.com/watch?v=aqz-KE-bpKQ',
      formats: [
        {
          format_id: '137',
          label: '1080p60 (mp4)',
          ext: 'mp4',
          resolution: '1920x1080',
          fps: 60,
          filesize_approx: 150000000,
          is_audio_only: false,
          needs_ffmpeg_merge: true,
        },
        {
          format_id: '18',
          label: '360p (mp4)',
          ext: 'mp4',
          resolution: '640x360',
          fps: 30,
          filesize_approx: 25000000,
          is_audio_only: false,
          needs_ffmpeg_merge: false,
        },
        {
          format_id: '140',
          label: 'Audio (128 kbps, m4a)',
          ext: 'm4a',
          resolution: 'audio only',
          fps: null,
          filesize_approx: 5000000,
          is_audio_only: true,
          needs_ffmpeg_merge: false,
        },
      ],
    };

    const dispatchSpy = vi.spyOn(coreClient, 'dispatch').mockImplementation(async (cmd, _payload) => {
      if (cmd === 'probe_media_url') {
        return mockProbeResult as any;
      }
      return undefined as any;
    });

    render(<AddDownloadDialog />);

    // Type a YouTube URL into the input
    const urlInput = screen.getByPlaceholderText(/https:\/\/example\.com\/file\.iso/i);
    fireEvent.change(urlInput, { target: { value: 'https://www.youtube.com/watch?v=aqz-KE-bpKQ' } });

    // Click inspect
    const inspectBtn = screen.getByRole('button', { name: /Inspect/i });
    fireEvent.click(inspectBtn);

    // Verify probe_media_url is dispatched
    await waitFor(() => {
      expect(dispatchSpy).toHaveBeenCalledWith(
        'probe_media_url',
        expect.objectContaining({ url: 'https://www.youtube.com/watch?v=aqz-KE-bpKQ' })
      );
    });

    // Check video title and quality options in UI
    await waitFor(() => {
      expect(screen.getByText('Sample Video 4K')).toBeInTheDocument();
      expect(screen.getByText(/1080p60 \(mp4\)/i)).toBeInTheDocument();
      expect(screen.getByText(/Requires ffmpeg merge/i)).toBeInTheDocument();
    });

    // Submit download
    const submitBtn = screen.getByRole('button', { name: /Download Now/i });
    fireEvent.click(submitBtn);

    await waitFor(() => {
      expect(dispatchSpy).toHaveBeenCalledWith(
        'add_download',
        expect.objectContaining({
          url: 'https://www.youtube.com/watch?v=aqz-KE-bpKQ',
          media_type: 'ytdlp',
          media_format_id: '137',
        })
      );
    });

    dispatchSpy.mockRestore();
  });

  it('renders badges for magnet, torrent, hls, dash, and ftp URLs', async () => {
    render(<AddDownloadDialog />);
    const urlInput = screen.getByPlaceholderText(/https:\/\/example\.com\/file\.iso/i);

    // 1. Magnet badge
    fireEvent.change(urlInput, { target: { value: 'magnet:?xt=urn:btih:0123456789abcdef' } });
    expect(screen.getByTestId('badge-magnet')).toHaveTextContent('MAGNET');

    // 2. Torrent badge
    fireEvent.change(urlInput, { target: { value: 'https://example.com/archlinux.torrent' } });
    expect(screen.getByTestId('badge-torrent')).toHaveTextContent('TORRENT');

    // 3. HLS badge
    fireEvent.change(urlInput, { target: { value: 'https://stream.example.com/live/master.m3u8' } });
    expect(screen.getByTestId('badge-hls')).toHaveTextContent('HLS');

    // 4. DASH badge
    fireEvent.change(urlInput, { target: { value: 'https://stream.example.com/dash/manifest.mpd' } });
    expect(screen.getByTestId('badge-dash')).toHaveTextContent('DASH');

    // 5. FTP badge
    fireEvent.change(urlInput, { target: { value: 'ftp://ftp.gnu.org/gnu/emacs/emacs-29.1.tar.gz' } });
    expect(screen.getByTestId('badge-ftp')).toHaveTextContent('FTP');
  });

  it('auto-selects cat-torrents category when a .torrent file or magnet link is entered', async () => {
    render(<AddDownloadDialog />);
    const urlInput = screen.getByPlaceholderText(/https:\/\/example\.com\/file\.iso/i);

    fireEvent.change(urlInput, { target: { value: 'magnet:?xt=urn:btih:fedcba9876543210' } });

    const categorySelect = screen.getByDisplayValue('Torrents') as HTMLSelectElement;
    expect(categorySelect.value).toBe('cat-torrents');
  });

  it('reads .torrent file selection into base64 and includes in add_download payload', async () => {
    const dispatchSpy = vi.spyOn(coreClient, 'dispatch').mockResolvedValue(undefined as never);

    render(<AddDownloadDialog />);

    const fakeTorrentBytes = new Uint8Array([100, 56, 58, 97, 110, 110]);
    const file = new File([fakeTorrentBytes], 'wired-cd.torrent', { type: 'application/x-bittorrent' });
    Object.defineProperty(file, 'arrayBuffer', {
      value: async () => fakeTorrentBytes.buffer,
    });

    const fileInput = document.querySelector('input[type="file"][accept=".torrent"]') as HTMLInputElement;
    expect(fileInput).not.toBeNull();

    fireEvent.change(fileInput, { target: { files: [file] } });

    await waitFor(() => {
      const urlInput = screen.getByPlaceholderText(/https:\/\/example\.com\/file\.iso/i) as HTMLInputElement;
      expect(urlInput.value).toBe('wired-cd.torrent');
    });

    const submitBtn = screen.getByRole('button', { name: /Download Now/i });
    fireEvent.click(submitBtn);

    await waitFor(() => {
      expect(dispatchSpy).toHaveBeenCalledWith(
        'add_download',
        expect.objectContaining({
          url: 'wired-cd.torrent',
          media_type: 'torrent',
          torrent_bytes_b64: btoa('d8:ann'),
        })
      );
    });

    dispatchSpy.mockRestore();
  });

  it('extracts dn parameter from magnet URL into filename input and avoids magnet-download placeholder', () => {
    render(<AddDownloadDialog />);
    const urlInput = screen.getByPlaceholderText(/https:\/\/example\.com\/file\.iso/i);

    fireEvent.change(urlInput, {
      target: {
        value: 'magnet:?xt=urn:btih:dd8255ecdc7ca55fb0bbf81323d87062db1f6d1c&dn=Big+Buck+Bunny',
      },
    });

    const fileNameInput = screen.getByPlaceholderText('filename.ext') as HTMLInputElement;
    expect(fileNameInput.value).toBe('Big Buck Bunny');
  });

  it('strips .torrent extension from filename input when selecting .torrent file and omits wrapper name on submit', async () => {
    const dispatchSpy = vi.spyOn(coreClient, 'dispatch').mockResolvedValue(undefined as never);

    render(<AddDownloadDialog />);

    const fakeTorrentBytes = new Uint8Array([100, 56, 58, 97, 110, 110]);
    const file = new File([fakeTorrentBytes], 'wired-cd (1).torrent', { type: 'application/x-bittorrent' });
    Object.defineProperty(file, 'arrayBuffer', {
      value: async () => fakeTorrentBytes.buffer,
    });

    const fileInput = document.querySelector('input[type="file"][accept=".torrent"]') as HTMLInputElement;
    expect(fileInput).not.toBeNull();

    fireEvent.change(fileInput, { target: { files: [file] } });

    await waitFor(() => {
      const fileNameInput = screen.getByPlaceholderText('filename.ext') as HTMLInputElement;
      expect(fileNameInput.value).toBe('wired-cd (1)');
    });

    const submitBtn = screen.getByRole('button', { name: /Download Now/i });
    fireEvent.click(submitBtn);

    await waitFor(() => {
      expect(dispatchSpy).toHaveBeenCalledWith(
        'add_download',
        expect.objectContaining({
          url: 'wired-cd (1).torrent',
          media_type: 'torrent',
        })
      );
    });

    dispatchSpy.mockRestore();
  });

  it('pre-fills clipboard URL without firing an unsolicited probe_url and displays inline error on add_download failure', async () => {
    const readTextMock = vi.fn().mockResolvedValue('https://private.example.com/one-time-token-link.zip');
    Object.defineProperty(navigator, 'clipboard', {
      value: { readText: readTextMock },
      configurable: true,
    });

    const dispatchSpy = vi.spyOn(coreClient, 'dispatch').mockImplementation(async (cmd) => {
      if (cmd === 'add_download') {
        throw new Error('Disk is full or URL rejected');
      }
      return undefined as any;
    });

    useFluxaStore.setState((s) => ({
      addDialogOpen: false,
      pendingCaptureRequest: null,
      settings: { ...s.settings, clipboard_monitor: true },
    }));
    useFluxaStore.getState().setAddDialogOpen(true);

    render(<AddDownloadDialog />);

    await waitFor(() => {
      const urlInput = screen.getByPlaceholderText(/https:\/\/example\.com\/file\.iso/i) as HTMLInputElement;
      expect(urlInput.value).toBe('https://private.example.com/one-time-token-link.zip');
    });

    // Must NOT have automatically probed the clipboard URL
    expect(dispatchSpy).not.toHaveBeenCalledWith('probe_url', expect.anything());
    expect(dispatchSpy).not.toHaveBeenCalledWith('probe_media_url', expect.anything());

    // Submitting when add_download rejects must surface the error inline
    const submitBtn = screen.getByRole('button', { name: /Download Now/i });
    fireEvent.click(submitBtn);

    await waitFor(() => {
      expect(screen.getByText('Disk is full or URL rejected')).toBeInTheDocument();
    });

    dispatchSpy.mockRestore();
  });
});
