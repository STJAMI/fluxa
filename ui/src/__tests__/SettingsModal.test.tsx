import { describe, it, expect, beforeEach, vi } from 'vitest';
import { render, screen, fireEvent, act } from '@testing-library/react';
import { SettingsModal } from '../components/settings/SettingsModal';
import { useFluxaStore } from '../store/useFluxaStore';
import { APP_NAME } from '../lib/brand.gen';
import { coreClient } from '../lib/coreClient';
import { NativeHostStatus } from '../lib/types.gen';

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

  it('navigates to Browser Integration section and renders Native Host status and install action', async () => {
    const mockStatus: NativeHostStatus = {
      registered: true,
      manifest_path: 'C:\\Users\\user\\AppData\\Roaming\\Fluxa\\native-messaging\\com.fluxa.host.json',
      host_exe_path: 'C:\\dev\\fluxa\\target\\release\\fluxa-host.exe',
      host_exists: true,
      valid: true,
    };
    const dispatchSpy = vi.spyOn(coreClient, 'dispatch').mockImplementation(async (cmd) => {
      if (cmd === 'get_native_host_status') {
        return mockStatus as any;
      }
      if (cmd === 'install_firefox_native_host') {
        return { ...mockStatus, registered: true, valid: true } as any;
      }
      return { ok: true } as any;
    });

    render(<SettingsModal />);

    // 1. Navigation item exists
    const browserNav = screen.getByRole('button', { name: /Browser Integration/i });
    expect(browserNav).toBeInTheDocument();
    await act(async () => {
      fireEvent.click(browserNav);
    });

    // 2. Renders section heading (Firefox + Chromium browsers)
    expect(screen.getByText(/Browser Integration \(Firefox, Chrome, Edge, Brave, Opera & Vivaldi\)/i)).toBeInTheDocument();
    expect(screen.getByText(/Native Messaging Bridge/i)).toBeInTheDocument();

    // 3. Displays status badge and paths
    expect(await screen.findByText(/Installed & Registered/i)).toBeInTheDocument();
    expect(await screen.findByText(mockStatus.host_exe_path)).toBeInTheDocument();

    // 4. Instructions for Firefox about:debugging and Chromium MV3 browsers
    expect(screen.getByText(/about:debugging/i)).toBeInTheDocument();
    expect(screen.getByText(/chrome:\/\/extensions/i)).toBeInTheDocument();
    expect(screen.getByText(/elfekgpegmoilplfnlbhonoieollpbcc/i)).toBeInTheDocument();

    // 5. Install / Repair button triggers command
    const installBtn = screen.getByRole('button', { name: /Install \/ Repair Bridge/i });
    expect(installBtn).toBeInTheDocument();
    await act(async () => {
      fireEvent.click(installBtn);
    });

    expect(dispatchSpy).toHaveBeenCalledWith('install_firefox_native_host');

    dispatchSpy.mockRestore();
  });

  it('renders Install Firefox Extension (AMO) button and opens the official AMO listing', async () => {
    const dispatchSpy = vi.spyOn(coreClient, 'dispatch').mockResolvedValue({
      registered: true,
      manifest_path: 'C:\\Users\\user\\AppData\\Roaming\\Fluxa\\native-messaging\\com.fluxa.host.json',
      host_exe_path: 'C:\\dev\\fluxa\\target\\release\\fluxa-host.exe',
      host_exists: true,
      valid: true,
    } as any);
    const openSpy = vi.spyOn(window, 'open').mockImplementation(() => null);

    render(<SettingsModal />);

    const browserNav = screen.getByRole('button', { name: /Browser Integration/i });
    await act(async () => {
      fireEvent.click(browserNav);
    });

    const amoBtn = screen.getByRole('button', { name: /Install Firefox Extension \(AMO\)/i });
    expect(amoBtn).toBeInTheDocument();
    fireEvent.click(amoBtn);

    expect(openSpy).toHaveBeenCalledWith(
      'https://addons.mozilla.org/firefox/addon/fluxa-integration/',
      '_blank',
      'noopener,noreferrer'
    );

    openSpy.mockRestore();
    dispatchSpy.mockRestore();
  });

  it('authorizes extra Chromium store extension IDs from Browser Integration settings', async () => {
    const storeId = 'bcdefghijklmnopabcdefghijklmnopa';
    const dispatchSpy = vi.spyOn(coreClient, 'dispatch').mockImplementation(async (cmd, payload: any) => {
      if (cmd === 'get_native_host_status') {
        return {
          registered: true,
          manifest_path: 'C:\\Users\\user\\AppData\\Roaming\\Fluxa\\native-messaging\\com.fluxa.host.json',
          host_exe_path: 'C:\\dev\\fluxa\\target\\release\\fluxa-host.exe',
          host_exists: true,
          valid: true,
          chromium_manifest_path: 'C:\\Users\\user\\AppData\\Roaming\\Fluxa\\native-messaging\\com.fluxa.host.chromium.json',
          chromium_registered: true,
          chromium_valid: true,
          chromium_extension_id: 'elfekgpegmoilplfnlbhonoieollpbcc',
          extra_chromium_extension_ids: [],
        } as any;
      }
      if (cmd === 'set_extra_chromium_extension_ids') {
        return {
          registered: true,
          manifest_path: 'C:\\Users\\user\\AppData\\Roaming\\Fluxa\\native-messaging\\com.fluxa.host.json',
          host_exe_path: 'C:\\dev\\fluxa\\target\\release\\fluxa-host.exe',
          host_exists: true,
          valid: true,
          chromium_registered: true,
          chromium_valid: true,
          chromium_extension_id: 'elfekgpegmoilplfnlbhonoieollpbcc',
          extra_chromium_extension_ids: payload?.ids || [],
        } as any;
      }
      return { ok: true } as any;
    });

    render(<SettingsModal />);
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: /Browser Integration/i }));
    });

    const idInput = await screen.findByLabelText(/Additional Store \/ Custom Chromium Extension IDs/i);
    fireEvent.change(idInput, { target: { value: storeId } });
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: /Authorize IDs/i }));
    });

    expect(dispatchSpy).toHaveBeenCalledWith('set_extra_chromium_extension_ids', { ids: [storeId] });
    dispatchSpy.mockRestore();
  });

  it('renders Media Tools section with sidecar status badges, versions, and saves custom paths', async () => {
    const mockSidecars = {
      yt_dlp: {
        available: true,
        path: 'C:\\bin\\yt-dlp.exe',
        version: '2024.11.04',
      },
      ffmpeg: {
        available: false,
        path: null,
        version: null,
      },
    };

    const dispatchSpy = vi.spyOn(coreClient, 'dispatch').mockImplementation(async (cmd, _payload) => {
      if (cmd === 'get_sidecar_status') {
        return mockSidecars as any;
      }
      if (cmd === 'update_settings') {
        return { ok: true } as any;
      }
      return undefined as any;
    });

    render(<SettingsModal />);

    // Click Media Tools navigation button
    const mediaNav = screen.getByRole('button', { name: /Media Tools/i });
    fireEvent.click(mediaNav);

    // Verify sidecar status fetched
    expect(dispatchSpy).toHaveBeenCalledWith('get_sidecar_status');

    // yt-dlp should show Found badge and version
    expect(await screen.findByText(/2024\.11\.04/, {}, { timeout: 4000 })).toBeInTheDocument();
    expect(screen.getByText('C:\\bin\\yt-dlp.exe')).toBeInTheDocument();

    // ffmpeg should show Not Found badge
    expect(screen.getByText(/Not Detected/i)).toBeInTheDocument();

    // Edit custom ffmpeg path
    const ffmpegInput = screen.getByLabelText(/Custom ffmpeg Path/i) as HTMLInputElement;
    act(() => {
      fireEvent.change(ffmpegInput, { target: { value: 'D:\\tools\\ffmpeg.exe' } });
    });
    expect(ffmpegInput.value).toBe('D:\\tools\\ffmpeg.exe');

    // Save changes
    const saveBtn = screen.getByRole('button', { name: 'Save Changes' });
    await act(async () => {
      fireEvent.click(saveBtn);
    });

    expect(dispatchSpy).toHaveBeenCalledWith(
      'update_settings',
      expect.objectContaining({
        ffmpeg_path: 'D:\\tools\\ffmpeg.exe',
      })
    );

    dispatchSpy.mockRestore();
  });

  it('renders and saves Temporary / Incomplete Downloads Folder (temp_dir)', async () => {
    const dispatchSpy = vi.spyOn(coreClient, 'dispatch').mockResolvedValue({ ok: true } as any);

    render(<SettingsModal />);

    // General section is displayed by default
    const tempInput = screen.getByLabelText(/Temporary \/ Incomplete Downloads Folder/i) as HTMLInputElement;
    expect(tempInput).toBeInTheDocument();

    act(() => {
      fireEvent.change(tempInput, { target: { value: 'D:\\FluxaTemp' } });
    });
    expect(tempInput.value).toBe('D:\\FluxaTemp');

    const saveBtn = screen.getByRole('button', { name: 'Save Changes' });
    await act(async () => {
      fireEvent.click(saveBtn);
    });

    expect(dispatchSpy).toHaveBeenCalledWith(
      'update_settings',
      expect.objectContaining({
        temp_dir: 'D:\\FluxaTemp',
      })
    );

    dispatchSpy.mockRestore();
  });
});
