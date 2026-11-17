import React, { useState } from 'react';
import { render, screen, fireEvent } from '@testing-library/react';
import { describe, it, expect, vi, beforeEach } from 'vitest';
import { DownloadListErrorBoundary } from '../components/downloads/DownloadListErrorBoundary';
import { coreClient } from '../lib/coreClient';

describe('DownloadListErrorBoundary', () => {
  beforeEach(() => {
    vi.restoreAllMocks();
  });

  const BombComponent: React.FC<{ shouldThrow: boolean }> = ({ shouldThrow }) => {
    if (shouldThrow) {
      throw new Error('Test exploded in DownloadList');
    }
    return <div data-testid="child-content">Normal Download List Content</div>;
  };

  it('renders children when there is no error', () => {
    render(
      <DownloadListErrorBoundary>
        <BombComponent shouldThrow={false} />
      </DownloadListErrorBoundary>
    );

    expect(screen.getByTestId('child-content')).toHaveTextContent('Normal Download List Content');
    expect(screen.queryByTestId('download-list-error-boundary')).toBeNull();
  });

  it('catches render error, shows fallback UI, and dispatches log_client_error to coreClient', async () => {
    const consoleErrorSpy = vi.spyOn(console, 'error').mockImplementation(() => {});
    const dispatchSpy = vi.spyOn(coreClient, 'dispatch').mockResolvedValue({ ok: true });

    render(
      <DownloadListErrorBoundary>
        <BombComponent shouldThrow={true} />
      </DownloadListErrorBoundary>
    );

    expect(screen.getByTestId('download-list-error-boundary')).toBeInTheDocument();
    expect(screen.getByText('Something went wrong in this view')).toBeInTheDocument();
    expect(screen.getByText('Test exploded in DownloadList')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /retry/i })).toBeInTheDocument();

    expect(dispatchSpy).toHaveBeenCalledWith('log_client_error', {
      message: 'Test exploded in DownloadList',
      stack: expect.any(String),
    });

    consoleErrorSpy.mockRestore();
  });

  it('resets error state when Retry button is clicked', () => {
    const consoleErrorSpy = vi.spyOn(console, 'error').mockImplementation(() => {});
    vi.spyOn(coreClient, 'dispatch').mockResolvedValue({ ok: true });

    const StatefulWrapper: React.FC = () => {
      const [explode, setExplode] = useState(true);
      return (
        <div>
          <button onClick={() => setExplode(false)}>Fix Bomb</button>
          <DownloadListErrorBoundary>
            <BombComponent shouldThrow={explode} />
          </DownloadListErrorBoundary>
        </div>
      );
    };

    render(<StatefulWrapper />);

    expect(screen.getByText('Something went wrong in this view')).toBeInTheDocument();

    // Fix the underlying cause
    fireEvent.click(screen.getByText('Fix Bomb'));

    // Click Retry on error boundary
    fireEvent.click(screen.getByRole('button', { name: /retry/i }));

    expect(screen.getByTestId('child-content')).toHaveTextContent('Normal Download List Content');
    expect(screen.queryByTestId('download-list-error-boundary')).toBeNull();

    consoleErrorSpy.mockRestore();
  });
});
