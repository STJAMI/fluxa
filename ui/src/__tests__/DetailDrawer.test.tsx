import { describe, it, expect, beforeEach } from 'vitest';
import { render, screen, fireEvent } from '@testing-library/react';
import { DetailDrawer } from '../components/drawer/DetailDrawer';
import { useFluxaStore } from '../store/useFluxaStore';

describe('DetailDrawer', () => {
  beforeEach(async () => {
    await useFluxaStore.getState().init();
    useFluxaStore.getState().openDrawer('dl-ubuntu-2404');
  });

  it('renders overview tab with live throughput for active download', () => {
    render(<DetailDrawer />);
    expect(screen.getByText('ubuntu-24.04-desktop-amd64.iso')).toBeInTheDocument();
    expect(screen.getByText('Live Throughput')).toBeInTheDocument();
    expect(screen.getByText('Overall Progress')).toBeInTheDocument();
  });

  it('switches tabs to Segments, Headers, Verify, and Notes', () => {
    render(<DetailDrawer />);

    const segmentsTab = screen.getByRole('tab', { name: /Segments/i });
    fireEvent.click(segmentsTab);
    expect(segmentsTab).toHaveAttribute('aria-selected', 'true');
    expect(screen.getByText(/Connection Segments/i)).toBeInTheDocument();

    const headersTab = screen.getByRole('tab', { name: /Headers/i });
    fireEvent.click(headersTab);
    expect(headersTab).toHaveAttribute('aria-selected', 'true');
    expect(screen.getByText(/Server Response Headers/i)).toBeInTheDocument();

    const verifyTab = screen.getByRole('tab', { name: /Verify/i });
    fireEvent.click(verifyTab);
    expect(verifyTab).toHaveAttribute('aria-selected', 'true');
    expect(screen.getByText(/Cryptographic Integrity/i)).toBeInTheDocument();

    const notesTab = screen.getByRole('tab', { name: /Notes/i });
    fireEvent.click(notesTab);
    expect(notesTab).toHaveAttribute('aria-selected', 'true');
    expect(screen.getByText(/Organization & Notes/i)).toBeInTheDocument();
  });

  it('closes drawer when clicking close button', () => {
    render(<DetailDrawer />);
    const closeBtn = screen.getByTitle('Close details');
    fireEvent.click(closeBtn);
    expect(useFluxaStore.getState().activeDrawerId).toBe(null);
  });

  it('renders short error summary and full raw error diagnostics in overview tab', () => {
    const rawError =
      'client error (Connect): invalid peer certificate: UnknownIssuer\n[openssl detail: verify failed]';
    useFluxaStore.setState((state) => ({
      ...state,
      downloads: {
        ...state.downloads,
        'dl-ubuntu-2404': {
          ...state.downloads['dl-ubuntu-2404'],
          status: 'failed',
          error: rawError,
        },
      },
    }));

    render(<DetailDrawer />);
    expect(screen.getByText('Certificate not valid for this host')).toBeInTheDocument();
    expect(screen.getByTestId('detail-drawer-error-full')).toHaveTextContent(
      rawError.replace(/\r?\n/g, ' ')
    );
    expect(screen.getByTestId('detail-drawer-error-full').textContent).toBe(rawError);
  });

  it('renders bittorrent swarm stats card for torrent and magnet downloads', () => {
    useFluxaStore.setState((state) => ({
      ...state,
      downloads: {
        ...state.downloads,
        'dl-ubuntu-2404': {
          ...state.downloads['dl-ubuntu-2404'],
          kind: 'torrent',
          peers: 18,
          upload_speed_bps: 250_000,
        },
      },
    }));

    render(<DetailDrawer />);
    expect(screen.getByTestId('detail-torrent-stats')).toBeInTheDocument();
    expect(screen.getByText('BitTorrent Swarm Stats')).toBeInTheDocument();
    expect(screen.getByText('18')).toBeInTheDocument();
    expect(screen.getByText('librqbit')).toBeInTheDocument();
  });
});
