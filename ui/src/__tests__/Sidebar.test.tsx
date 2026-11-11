import { describe, it, expect, beforeEach } from 'vitest';
import { render, screen, fireEvent } from '@testing-library/react';
import { Sidebar } from '../components/layout/Sidebar';
import { useFluxaStore } from '../store/useFluxaStore';
import { APP_NAME } from '../lib/brand.gen';

describe('Sidebar', () => {
  beforeEach(async () => {
    await useFluxaStore.getState().init();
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
});
