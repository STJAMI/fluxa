import { describe, it, expect, beforeEach } from 'vitest';
import { render, screen, fireEvent } from '@testing-library/react';
import { SettingsModal } from '../components/settings/SettingsModal';
import { useFluxaStore } from '../store/useFluxaStore';
import { APP_NAME } from '../lib/brand.gen';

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
});
