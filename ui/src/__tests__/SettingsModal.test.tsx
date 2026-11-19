import { describe, it, expect, beforeEach, vi } from 'vitest';
import { render, screen, fireEvent, act } from '@testing-library/react';
import { SettingsModal } from '../components/settings/SettingsModal';
import { useFluxaStore } from '../store/useFluxaStore';
import { APP_NAME } from '../lib/brand.gen';
import { coreClient } from '../lib/coreClient';

describe('SettingsModal', () => {
  beforeEach(async () => {
    await useFluxaStore.getState().init();
    useFluxaStore.getState().setSettingsOpen(true);
  });

  it('renders settings categories and general section', () => {
    render(<SettingsModal />);
    expect(screen.getByText('Fluxa Settings')).toBeInTheDocument();
    expect(screen.getByText('General Preferences')).toBeInTheDocument();
  });

  it('navigates to Connection, Appearance, and About sections', () => {
    render(<SettingsModal />);

    const connectionNav = screen.getByRole('button', { name: 'Connection' });
    fireEvent.click(connectionNav);
    expect(screen.getByText('Connection & Acceleration')).toBeInTheDocument();

    const appearanceNav = screen.getByRole('button', { name: 'Appearance' });
    fireEvent.click(appearanceNav);
    expect(screen.getByText('Appearance & Design')).toBeInTheDocument();

    const aboutNav = screen.getByRole('button', { name: 'About' });
    fireEvent.click(aboutNav);
    expect(screen.getByText(APP_NAME)).toBeInTheDocument();
  });

  it('closes settings on cancel button click', () => {
    render(<SettingsModal />);
    const cancelBtn = screen.getByRole('button', { name: 'Cancel' });
    fireEvent.click(cancelBtn);
    expect(useFluxaStore.getState().settingsOpen).toBe(false);
  });

  it('renders saved Network retries, saves changed value, and rejects 21 and -1', async () => {
    const currentSettings = useFluxaStore.getState().settings;
    useFluxaStore.setState({
      settings: { ...currentSettings, max_network_retries: 5 },
    });

    const dispatchSpy = vi.spyOn(coreClient, 'dispatch').mockResolvedValue({ ok: true } as any);

    render(<SettingsModal />);

    // Navigate to Connection section
    const connectionNav = screen.getByRole('button', { name: 'Connection' });
    fireEvent.click(connectionNav);

    // 1. Renders saved value
    const retryInput = screen.getByLabelText('Network retries') as HTMLInputElement;
    expect(retryInput).toBeInTheDocument();
    expect(retryInput.value).toBe('5');
    expect(
      screen.getByText(/Automatic retries for temporary network errors/i)
    ).toBeInTheDocument();
    expect(
      screen.getByText(/Changes also apply to downloads currently retrying/i)
    ).toBeInTheDocument();

    // 2. Rejects / clamps 21 to 20
    act(() => {
      fireEvent.change(retryInput, { target: { value: '21' } });
    });
    expect(retryInput.value).toBe('20');

    // 3. Rejects / clamps -1 to 0
    act(() => {
      fireEvent.change(retryInput, { target: { value: '-1' } });
    });
    expect(retryInput.value).toBe('0');

    // 4. Sets a valid changed value (e.g. 7) and saves
    act(() => {
      fireEvent.change(retryInput, { target: { value: '7' } });
    });
    expect(retryInput.value).toBe('7');

    const saveBtn = screen.getByRole('button', { name: 'Save Changes' });
    await act(async () => {
      fireEvent.click(saveBtn);
    });

    expect(dispatchSpy).toHaveBeenCalledWith(
      'update_settings',
      expect.objectContaining({
        max_network_retries: 7,
      })
    );

    dispatchSpy.mockRestore();
  });
});
