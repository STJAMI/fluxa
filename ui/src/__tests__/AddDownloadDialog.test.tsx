import { describe, it, expect, beforeEach } from 'vitest';
import { render, screen, fireEvent } from '@testing-library/react';
import { AddDownloadDialog } from '../components/dialogs/AddDownloadDialog';
import { useFluxaStore } from '../store/useFluxaStore';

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
});
