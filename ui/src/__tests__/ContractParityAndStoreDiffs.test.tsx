import { describe, it, expect, beforeEach, vi } from 'vitest';
import { render, screen, fireEvent, act } from '@testing-library/react';
import { useFluxaStore } from '../store/useFluxaStore';
import { Sidebar } from '../components/layout/Sidebar';
import { DownloadRow } from '../components/downloads/DownloadRow';
import { Category, DownloadItem } from '../lib/types.gen';

describe('Rust <-> UI Contract Parity & Store Diffs', () => {
  beforeEach(async () => {
    await useFluxaStore.getState().init();
  });

  it('renders colored icons in Sidebar and DownloadRow and filters accurately with canonical Rust category IDs', () => {
    const canonicalCategories: Category[] = [
      { id: 'video', name: 'Video', extensions: ['mp4'], default_dir: 'D:\\Downloads\\Video', color: '#F472B6', domain_rules: [] },
      { id: 'torrents', name: 'Torrents', extensions: ['torrent'], default_dir: 'D:\\Downloads\\Torrents', color: '#A78BFA', domain_rules: [] },
      { id: 'other', name: 'Other', extensions: [], default_dir: 'D:\\Downloads', color: '#9AA3B8', domain_rules: [] },
    ];

    const videoDl: DownloadItem = {
      id: 'dl-canon-video',
      url: 'https://example.com/movie.mp4',
      final_url: null,
      mirrors: [],
      file_name: 'movie.mp4',
      dir: 'D:\\Downloads\\Video',
      size: 10_000_000,
      downloaded: 5_000_000,
      status: 'downloading',
      kind: 'https',
      mode: 'segmented',
      category_id: 'video',
      queue_id: 'main',
      max_connections: 8,
      speed_limit_bps: null,
      speed_bps: 1_000_000,
      eta_secs: 5,
      created_at: Date.now(),
      completed_at: null,
      referer: null,
      user_agent: null,
      headers: {},
      etag: null,
      last_modified: null,
      checksum_algo: null,
      expected_checksum: null,
      computed_checksum: null,
      error: null,
      segments: [],
      post_action: { type: 'none' },
      tags: [],
      rating: 0,
      notes: '',
      page_url: null,
      revision: 1,
    };

    const torrentDl: DownloadItem = {
      ...videoDl,
      id: 'dl-canon-torrent',
      url: 'magnet:?xt=urn:btih:0123456789abcdef',
      file_name: 'ubuntu.iso',
      kind: 'magnet',
      category_id: 'torrents',
    };

    useFluxaStore.setState({
      categories: canonicalCategories,
      downloads: { [videoDl.id]: videoDl, [torrentDl.id]: torrentDl },
      downloadIds: [videoDl.id, torrentDl.id],
      activeFilter: { type: 'all' },
    });

    const { container: sidebarContainer } = render(<Sidebar />);
    // Canonical 'video' and 'torrents' must render purple & cyan icons (not fallback muted folder)
    expect(sidebarContainer.querySelector('svg.text-purple-400')).not.toBeNull();
    expect(sidebarContainer.querySelector('svg.text-cyan-400')).not.toBeNull();

    // Clicking "Video" sets canonical categoryId = 'video'
    fireEvent.click(screen.getByTitle('Video'));
    expect(useFluxaStore.getState().activeFilter).toEqual({ type: 'category', categoryId: 'video' });

    const { container: rowContainer } = render(
      <DownloadRow
        item={videoDl}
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
    expect(rowContainer.querySelector('svg.text-purple-400')).not.toBeNull();
  });

  it('flushPendingDiffs updates torrent peers & upload_speed_bps and clears stale error when diff.error is null', async () => {
    const rafCallbacks: FrameRequestCallback[] = [];
    const origRaf = globalThis.requestAnimationFrame;
    globalThis.requestAnimationFrame = ((cb: FrameRequestCallback) => {
      rafCallbacks.push(cb);
      return rafCallbacks.length;
    }) as typeof requestAnimationFrame;

    try {
      const torrentItem: DownloadItem = {
        id: 'dl-torrent-live',
        url: 'magnet:?xt=urn:btih:0123456789abcdef',
        final_url: null,
        mirrors: [],
        file_name: 'debian.iso',
        dir: 'D:\\Downloads',
        size: 100_000_000,
        downloaded: 20_000_000,
        status: 'retrying',
        kind: 'magnet',
        mode: 'single',
        category_id: 'torrents',
        queue_id: 'main',
        max_connections: 8,
        speed_limit_bps: null,
        speed_bps: 0,
        eta_secs: null,
        created_at: Date.now(),
        completed_at: null,
        referer: null,
        user_agent: null,
        headers: {},
        etag: null,
        last_modified: null,
        checksum_algo: null,
        expected_checksum: null,
        computed_checksum: null,
        error: 'Retrying after transient timeout (attempt 1/5)',
        segments: [],
        post_action: { type: 'none' },
        tags: [],
        rating: 0,
        notes: '',
        page_url: null,
        revision: 1,
        upload_speed_bps: 0,
        peers: 0,
      };

      useFluxaStore.setState({
        downloads: { [torrentItem.id]: torrentItem },
        downloadIds: [torrentItem.id],
      });

      act(() => {
        useFluxaStore.getState().handleCoreEvent({
          event: 'progress_batch',
          payload: {
            timestamp_ms: Date.now(),
            global_speed_bps: 4_500_000,
            active_count: 1,
            diffs: [
              {
                id: torrentItem.id,
                revision: 2,
                downloaded: 25_000_000,
                size: 100_000_000,
                speed_bps: 4_500_000,
                eta_secs: 16,
                status: 'downloading',
                error: null,
                segments: [],
                upload_speed_bps: 320_000,
                peers: 27,
              },
            ],
          },
        });
        while (rafCallbacks.length > 0) {
          const cb = rafCallbacks.shift();
          cb?.(performance.now());
        }
      });

      const updated = useFluxaStore.getState().downloads[torrentItem.id];
      expect(updated.peers).toBe(27);
      expect(updated.upload_speed_bps).toBe(320_000);
      expect(updated.error).toBeNull();
      expect(updated.status).toBe('downloading');
    } finally {
      globalThis.requestAnimationFrame = origRaf;
    }
  });
});
