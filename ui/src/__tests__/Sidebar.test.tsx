import { describe, it, expect, beforeEach } from 'vitest';
import { render, screen, fireEvent } from '@testing-library/react';
import { Sidebar } from '../components/layout/Sidebar';
import { useFluxaStore } from '../store/useFluxaStore';
import { APP_NAME } from '../lib/brand.gen';

describe('Sidebar', () => {
  beforeEach(async () => {
    await useFluxaStore.getState().init();
    useFluxaStore.setState({ sidebarCollapsed: false });
  });

  it('renders branding and status filters', () => {
    render(<Sidebar />);
    expect(screen.getByText(APP_NAME)).toBeInTheDocument();
    expect(screen.getByText('All Downloads')).toBeInTheDocument();
    expect(screen.getByText('Downloading')).toBeInTheDocument();
    expect(screen.getByText('Completed')).toBeInTheDocument();
  });

  it('changes active filter when clicking on Completed', () => {
    render(<Sidebar />);
    const completedBtn = screen.getByText('Completed');
    fireEvent.click(completedBtn);

    const activeFilter = useFluxaStore.getState().activeFilter;
    expect(activeFilter).toEqual({ type: 'status', status: 'completed' });
  });

  it('toggles collapsed state on button click', () => {
    render(<Sidebar />);
    const initialCollapsed = useFluxaStore.getState().sidebarCollapsed;
    const collapseBtn = screen.getByTitle(/collapse sidebar|expand sidebar/i);
    fireEvent.click(collapseBtn);
    expect(useFluxaStore.getState().sidebarCollapsed).toBe(!initialCollapsed);
  });

  it('renders the interactive Scheduler button and opens the scheduler modal on click', () => {
    render(<Sidebar />);
    const schedulerRow = screen.getByTestId('sidebar-scheduler-row');
    expect(schedulerRow).toBeInTheDocument();
    expect(schedulerRow).toHaveTextContent('Scheduler');
    fireEvent.click(schedulerRow);
    expect(useFluxaStore.getState().schedulerOpen).toBe(true);
  });

  it('asserts active sidebar item has aria-current="page" and accent styling while inactive items do not', () => {
    useFluxaStore.setState({ activeFilter: { type: 'all' } });
    render(<Sidebar />);

    const allBtn = screen.getByRole('button', { name: /all downloads/i });
    const downloadingBtn = screen.getByRole('button', { name: /downloading/i });
    const completedBtn = screen.getByRole('button', { name: /completed/i });

    // Active item has aria-current="page" and active class
    expect(allBtn).toHaveAttribute('aria-current', 'page');
    expect(allBtn.className).toContain('sidebar-item-active');
    expect(allBtn.className).toContain('font-semibold');

    // Inactive items do NOT have aria-current and have inactive styling
    expect(downloadingBtn).not.toHaveAttribute('aria-current');
    expect(downloadingBtn.className).not.toContain('sidebar-item-active');
    expect(downloadingBtn.className).toContain('font-medium');

    expect(completedBtn).not.toHaveAttribute('aria-current');
    expect(completedBtn.className).not.toContain('sidebar-item-active');

    // Click Downloading -> transfers active indicator
    fireEvent.click(downloadingBtn);
    expect(downloadingBtn).toHaveAttribute('aria-current', 'page');
    expect(downloadingBtn.className).toContain('sidebar-item-active');
    expect(downloadingBtn.className).toContain('font-semibold');

    expect(allBtn).not.toHaveAttribute('aria-current');
    expect(allBtn.className).not.toContain('sidebar-item-active');
  });
});
