import { describe, it, expect, vi } from 'vitest';
import { render, screen, fireEvent } from '@testing-library/react';
import { DownloadRow } from '../components/downloads/DownloadRow';
import { DownloadItem } from '../lib/types.gen';

const sampleItem: DownloadItem = {
  id: 'dl-test-row-1',
  url: 'https://releases.ubuntu.com/24.04/ubuntu-24.04-desktop-amd64.iso',
  mirrors: [],
  file_name: 'ubuntu-24.04-desktop-amd64.iso',
  dir: 'C:\\Downloads',
  size: 5_153_960_960,
  downloaded: 2_576_980_480,
  status: 'downloading',
  kind: 'https',
  mode: 'segmented',
  category_id: 'cat-programs',
  max_connections: 8,
  speed_bps: 25_000_000,
  eta_secs: 103,
  created_at: Date.now(),
  headers: {},
  segments: [
    { idx: 0, start: 0, end: 1_000_000, downloaded: 500_000, active: true, speed_bps: 5_000_000 },
  ],
  post_action: { type: 'none' },
  tags: ['iso'],
  rating: 4,
  notes: 'Ubuntu test',
};

describe('DownloadRow', () => {
  it('renders filename, progress percentage, and speed', () => {
    const onSelect = vi.fn();
    const onOpenDrawer = vi.fn();
    const onPause = vi.fn();
    const onResume = vi.fn();
    const onRetry = vi.fn();
    const onDelete = vi.fn();

    render(
      <DownloadRow
        item={sampleItem}
        selected={false}
        compact={false}
        onSelect={onSelect}
        onOpenDrawer={onOpenDrawer}
        onPause={onPause}
        onResume={onResume}
        onRetry={onRetry}
        onDelete={onDelete}
      />
    );

    expect(screen.getByText('ubuntu-24.04-desktop-amd64.iso')).toBeInTheDocument();
    expect(screen.getByText('50%')).toBeInTheDocument();
    expect(screen.getByText('23.8 MB/s')).toBeInTheDocument();
    expect(screen.getByText('1m 43s')).toBeInTheDocument();
  });

  it('triggers onSelect when clicked', () => {
    const onSelect = vi.fn();
    render(
      <DownloadRow
        item={sampleItem}
        selected={false}
        compact={false}
        onSelect={onSelect}
        onOpenDrawer={vi.fn()}
        onPause={vi.fn()}
        onResume={vi.fn()}
        onRetry={vi.fn()}
        onDelete={vi.fn()}
      />
    );

    const row = screen.getByText('ubuntu-24.04-desktop-amd64.iso').closest('div[class*="group"]');
    if (row) {
      fireEvent.click(row);
      expect(onSelect).toHaveBeenCalled();
    }
  });

  it('triggers onPause when clicking pause action button', () => {
    const onPause = vi.fn();
    render(
      <DownloadRow
        item={sampleItem}
        selected={false}
        compact={false}
        onSelect={vi.fn()}
        onOpenDrawer={vi.fn()}
        onPause={onPause}
        onResume={vi.fn()}
        onRetry={vi.fn()}
        onDelete={vi.fn()}
      />
    );

    const pauseBtn = screen.getByTitle('Pause');
    fireEvent.click(pauseBtn);
    expect(onPause).toHaveBeenCalledWith('dl-test-row-1');
  });

  it('renders short human error message in row with full error in title', () => {
    const errorItem: DownloadItem = {
      ...sampleItem,
      status: 'failed',
      error: 'client error (Connect): invalid peer certificate: UnknownIssuer',
    };

    render(
      <DownloadRow
        item={errorItem}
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

    expect(screen.getByText('Certificate not valid for this host')).toBeInTheDocument();
    const errorBadge = screen.getByTitle('client error (Connect): invalid peer certificate: UnknownIssuer');
    expect(errorBadge).toBeInTheDocument();
  });

  it('renders progress bar fill matching 4.7% with bg-gradient-progress in dark and light themes', () => {
    const lowProgressItem: DownloadItem = {
      ...sampleItem,
      size: 1_000_000_000,
      downloaded: 47_000_000, // 4.7%
      status: 'downloading',
    };

    // Test in default (dark) theme
    const { unmount } = render(
      <DownloadRow
        item={lowProgressItem}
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

    expect(screen.getByText('4.7%')).toBeInTheDocument();
    const fill = screen.getByTestId('download-progressbar-fill');
    expect(fill).toBeInTheDocument();
    expect(fill).toHaveClass('bg-gradient-progress');
    expect(fill).toHaveStyle({ width: '4.7%', minWidth: '4px' });

    unmount();

    // Test in light theme
    document.documentElement.setAttribute('data-theme', 'light');
    render(
      <DownloadRow
        item={lowProgressItem}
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

    expect(screen.getByText('4.7%')).toBeInTheDocument();
    const fillLight = screen.getByTestId('download-progressbar-fill');
    expect(fillLight).toBeInTheDocument();
    expect(fillLight).toHaveClass('bg-gradient-progress');
    expect(fillLight).toHaveStyle({ width: '4.7%', minWidth: '4px' });

    // Clean up
    document.documentElement.removeAttribute('data-theme');
  });

  it('renders distinct Link Expired status badge and warning fill for link_expired items', () => {
    const expiredItem: DownloadItem = {
      ...sampleItem,
      status: 'link_expired',
      error: 'HTTP 403: Link expired. Click Refresh Link to resume.',
    };

    render(
      <DownloadRow
        item={expiredItem}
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

    const badge = screen.getByTestId('status-badge');
    expect(badge).toHaveTextContent('Link Expired');
    expect(badge).not.toHaveTextContent('Queued');

    const fill = screen.getByTestId('download-progressbar-fill');
    expect(fill).toHaveClass('bg-status-warning');
  });

  it('renders "Size unknown" instead of "0 B of 0 B" on failed items when size is unknown', () => {
    const failedUnknownSizeItem: DownloadItem = {
      ...sampleItem,
      status: 'failed',
      size: null,
      downloaded: 0,
      error: 'HTTP 404 Not Found',
    };

    render(
      <DownloadRow
        item={failedUnknownSizeItem}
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

    expect(screen.getByText('Size unknown')).toBeInTheDocument();
    expect(screen.queryByText('0 B of 0 B')).not.toBeInTheDocument();
  });

  it('error label uses available width with flex-1 min-w-0 truncate and provides full error on hover', () => {
    const fullError = 'error trying to connect: tcp connect error: No connection could be made because the target machine actively refused it. (os error 10061)';
    const failedItem: DownloadItem = {
      ...sampleItem,
      status: 'failed',
      error: fullError,
    };

    render(
      <DownloadRow
        item={failedItem}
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

    const errorLabel = screen.getByTestId('download-error-label');
    expect(errorLabel).toBeInTheDocument();
    expect(errorLabel).toHaveClass('min-w-0');
    expect(errorLabel).toHaveClass('flex-1');
    expect(errorLabel).toHaveClass('truncate');
    expect(errorLabel).toHaveAttribute('title', fullError);
  });

  it('renders progress percentage and size with whitespace-nowrap and gap-2 to prevent collision', () => {
    const completedItem: DownloadItem = {
      ...sampleItem,
      status: 'completed',
      downloaded: 976_600,
      size: 976_600,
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

    const progressCol = screen.getByTestId('download-progress-segments');
    const metadataRow = progressCol.firstElementChild;
    expect(metadataRow).toHaveClass('gap-2');
    const percentEl = screen.getByText('100%');
    expect(percentEl).toHaveClass('whitespace-nowrap', 'shrink-0');
    const sizeEl = screen.getByText(/953\.7 KB of 953\.7 KB/);
    expect(sizeEl).toHaveClass('whitespace-nowrap', 'truncate', 'min-w-0');
  });
});
