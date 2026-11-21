import { describe, it, expect, beforeEach, vi } from 'vitest';
import { render, screen, fireEvent, waitFor } from '@testing-library/react';
import { CountdownDialog } from '../components/dialogs/CountdownDialog';
import { useFluxaStore } from '../store/useFluxaStore';
import { coreClient } from '../lib/coreClient';

describe('CountdownDialog Component', () => {
  beforeEach(async () => {
    vi.clearAllMocks();
    useFluxaStore.setState({
      countdownActive: false,
      countdownAction: null,
      countdownSecondsRemaining: 0,
    });
  });

  it('renders nothing when countdown is inactive', () => {
    const { container } = render(<CountdownDialog />);
    expect(container.firstChild).toBeNull();
  });

  it('renders dialog with action name and seconds left when active', () => {
    useFluxaStore.setState({
      countdownActive: true,
      countdownAction: { type: 'sleep' },
      countdownSecondsRemaining: 45,
    });

    render(<CountdownDialog />);

    expect(screen.getByRole('alertdialog')).toBeInTheDocument();
    expect(screen.getByText('Scheduled Action in Progress')).toBeInTheDocument();
    expect(screen.getByText('Sleep computer')).toBeInTheDocument();
    expect(screen.getByTestId('countdown-seconds-display')).toHaveTextContent('45s');
    expect(screen.getByTestId('cancel-countdown-btn')).toBeInTheDocument();
  });

  it('renders shutdown action name correctly', () => {
    useFluxaStore.setState({
      countdownActive: true,
      countdownAction: { type: 'shutdown' },
      countdownSecondsRemaining: 60,
    });

    render(<CountdownDialog />);
    expect(screen.getByText('Shut down computer')).toBeInTheDocument();
  });

  it('cancels countdown and closes dialog when Cancel Action button is clicked', async () => {
    const dispatchSpy = vi.spyOn(coreClient, 'dispatch');

    useFluxaStore.setState({
      countdownActive: true,
      countdownAction: { type: 'sleep' },
      countdownSecondsRemaining: 30,
    });

    render(<CountdownDialog />);

    const cancelBtn = screen.getByTestId('cancel-countdown-btn');
    fireEvent.click(cancelBtn);

    await waitFor(() => {
      expect(dispatchSpy).toHaveBeenCalledWith('cancel_finish_action_countdown');
      expect(useFluxaStore.getState().countdownActive).toBe(false);
    });
  });

  it('cancels countdown when Escape key is pressed', async () => {
    const dispatchSpy = vi.spyOn(coreClient, 'dispatch');

    useFluxaStore.setState({
      countdownActive: true,
      countdownAction: { type: 'hibernate' },
      countdownSecondsRemaining: 20,
    });

    render(<CountdownDialog />);

    fireEvent.keyDown(screen.getByRole('alertdialog'), { key: 'Escape' });

    await waitFor(() => {
      expect(dispatchSpy).toHaveBeenCalledWith('cancel_finish_action_countdown');
      expect(useFluxaStore.getState().countdownActive).toBe(false);
    });
  });
});
