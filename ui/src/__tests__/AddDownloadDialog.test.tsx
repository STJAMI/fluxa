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
      rating: 0,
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
});
