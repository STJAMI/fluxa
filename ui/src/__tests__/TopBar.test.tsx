import { describe, it, expect, beforeEach } from 'vitest';
import { render, screen, fireEvent } from '@testing-library/react';
import { TopBar } from '../components/layout/TopBar';
import { useFluxaStore } from '../store/useFluxaStore';

describe('TopBar', () => {
  beforeEach(async () => {
    await useFluxaStore.getState().init();
  });

  it('renders Add URL button and search input', () => {
    render(<TopBar />);
    expect(screen.getByText('Add URL')).toBeInTheDocument();
    expect(screen.getByPlaceholderText(/search downloads/i)).toBeInTheDocument();
  });

  it('updates search query in store when user types', () => {
    render(<TopBar />);
    const input = screen.getByPlaceholderText(/search downloads/i);
    fireEvent.change(input, { target: { value: 'ubuntu' } });
    expect(useFluxaStore.getState().searchQuery).toBe('ubuntu');
  });

  it('opens add download dialog when clicking Add URL button', () => {
    render(<TopBar />);
    const addBtn = screen.getByText('Add URL');
    fireEvent.click(addBtn);
    expect(useFluxaStore.getState().addDialogOpen).toBe(true);
  });

  it('toggles density mode when density button is clicked', () => {
    render(<TopBar />);
    const initialDensity = useFluxaStore.getState().compactDensity;
    const densityBtn = screen.getByTitle(/density/i);
    fireEvent.click(densityBtn);
    expect(useFluxaStore.getState().compactDensity).toBe(!initialDensity);
  });
});
