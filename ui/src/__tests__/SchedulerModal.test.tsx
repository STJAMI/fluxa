import { describe, it, expect, beforeEach, vi } from 'vitest';
import { render, screen, fireEvent, waitFor } from '@testing-library/react';
import { useFluxaStore } from '../store/useFluxaStore';
import { SchedulerModal } from '../components/scheduler/SchedulerModal';
import {
  validateScheduleForm,
  computeNextRunPreview,
  isOvernightWindow,
  DAY_NAMES,
} from '../components/scheduler/schedulerUtils';
import { coreClient } from '../lib/coreClient';

describe('Scheduler Logic & Validation (schedulerUtils)', () => {
  it('validates start and stop time formats and day selection', () => {
    // Missing / invalid start time
    expect(validateScheduleForm('invalid', '06:00', [1, 2])).toContain('Start time is required');
    expect(validateScheduleForm('25:00', '06:00', [1, 2])).toContain('Start time is required');

    // Invalid stop time
    expect(validateScheduleForm('22:00', '24:00', [1, 2])).toContain('Stop time must be in valid HH:MM format');

    // Identical start and stop time
    expect(validateScheduleForm('10:00', '10:00', [1, 2])).toContain('Start time and stop time cannot be identical');

    // No days selected
    expect(validateScheduleForm('22:00', '06:00', [])).toContain('Select at least one day of the week');

    // Valid same-day and overnight
    expect(validateScheduleForm('02:00', '06:00', [0, 1])).toBeNull();
    expect(validateScheduleForm('23:00', '05:00', [1, 2, 3])).toBeNull();
    // Valid without stop time
    expect(validateScheduleForm('23:00', null, [1, 2, 3])).toBeNull();
  });

  it('detects overnight windows accurately', () => {
    expect(isOvernightWindow('22:00', '06:00')).toBe(true);
    expect(isOvernightWindow('23:30', '02:15')).toBe(true);
    expect(isOvernightWindow('08:00', '17:00')).toBe(false);
    expect(isOvernightWindow('22:00', null)).toBe(false);
  });

  it('computes next-run preview for disabled, active, and upcoming windows', () => {
    const fixedNow = new Date('2026-11-19T20:00:00'); // Thursday (day 4), 20:00

    // 1. Disabled
    const disabled = computeNextRunPreview('22:00', '06:00', [1, 2, 3, 4], false, fixedNow);
    expect(disabled.statusText).toBe('Schedule disabled');
    expect(disabled.isActiveNow).toBe(false);

    // 2. Upcoming later today (Thursday 20:00 -> 22:00)
    const upcomingToday = computeNextRunPreview('22:00', '06:00', [4], true, fixedNow);
    expect(upcomingToday.statusText).toContain('Next run: Today at 22:00');
    expect(upcomingToday.isOvernight).toBe(true);
    expect(upcomingToday.isActiveNow).toBe(false);

    // 3. Active now (Thursday 20:00 inside 18:00 - 23:00)
    const activeSameDay = computeNextRunPreview('18:00', '23:00', [4], true, fixedNow);
    expect(activeSameDay.statusText).toContain('Active now until 23:00');
    expect(activeSameDay.isActiveNow).toBe(true);

    // 4. Active now overnight (Thursday 20:00 inside 19:00 - 05:00)
    const activeOvernight = computeNextRunPreview('19:00', '05:00', [4], true, fixedNow);
    expect(activeOvernight.isActiveNow).toBe(true);
    expect(activeOvernight.isOvernight).toBe(true);

    // 5. Next run tomorrow (Friday day 5)
    const upcomingTomorrow = computeNextRunPreview('10:00', '14:00', [5], true, fixedNow);
    expect(upcomingTomorrow.statusText).toBe('Next run: Tomorrow at 10:00');
  });
});

describe('SchedulerModal Component', () => {
  beforeEach(() => {
    useFluxaStore.setState({
      schedulerOpen: true,
      activeSchedulerQueueId: 'main',
      queues: [
        { id: 'main', name: 'Main Queue', max_parallel: 4, schedule_id: null, speed_limit_bps: null },
        { id: 'night', name: 'Night Queue', max_parallel: 2, schedule_id: 's-night', speed_limit_bps: null },
      ],
      schedules: [
        {
          id: 's-night',
          name: 'Night Schedule',
          start_time: '23:00',
          stop_time: '06:00',
          days_of_week: [0, 1, 2, 3, 4, 5, 6],
          repeat: true,
          action_on_finish: { type: 'none' },
          speed_limit_during_bps: null,
          enabled: true,
        },
      ],
    });
  });

  it('renders schedule configuration, window end behavior explanation, and saves changes', async () => {
    const dispatchSpy = vi.spyOn(coreClient, 'dispatch');
    render(<SchedulerModal />);

    expect(screen.getByText('Download Scheduler')).toBeDefined();
    expect(screen.getByText(/When the schedule window ends, currently active downloads finish their current task/i)).toBeDefined();

    // Enable schedule for Main Queue
    const toggle = screen.getByTestId('schedule-enable-toggle');
    fireEvent.click(toggle);

    // Change start time
    const startInput = screen.getByTestId('sched-start-time-input');
    fireEvent.change(startInput, { target: { value: '21:30' } });

    // Submit form
    const saveBtn = screen.getByTestId('save-schedule-btn');
    fireEvent.click(saveBtn);

    await waitFor(() => {
      expect(dispatchSpy).toHaveBeenCalledWith(
        'upsert_schedule',
        expect.objectContaining({
          start_time: '21:30',
          enabled: true,
        })
      );
    });

    dispatchSpy.mockRestore();
  });

  it('displays overnight window banner when start time is greater than stop time', () => {
    render(<SchedulerModal />);

    // Switch to night queue (23:00 to 06:00)
    fireEvent.click(screen.getByText('Night Queue'));

    expect(screen.getByTestId('overnight-window-banner')).toBeDefined();
    expect(screen.getByTestId('overnight-window-banner').textContent).toContain('Overnight Window:');
  });

  it('displays validation error if start and stop time are identical', async () => {
    render(<SchedulerModal />);

    const toggle = screen.getByTestId('schedule-enable-toggle');
    fireEvent.click(toggle);

    const startInput = screen.getByTestId('sched-start-time-input');
    const stopInput = screen.getByTestId('sched-stop-time-input');
    fireEvent.change(startInput, { target: { value: '15:00' } });
    fireEvent.change(stopInput, { target: { value: '15:00' } });

    const saveBtn = screen.getByTestId('save-schedule-btn');
    fireEvent.click(saveBtn);

    expect(screen.getByTestId('schedule-error-message').textContent).toContain(
      'Start time and stop time cannot be identical'
    );
  });

  it('allows selecting and saving post-queue finish action', async () => {
    const dispatchSpy = vi.spyOn(coreClient, 'dispatch');
    render(<SchedulerModal />);

    // Select sleep action
    const actionSelect = screen.getByTestId('post-queue-action-select');
    fireEvent.change(actionSelect, { target: { value: 'sleep' } });

    // Save schedule
    const saveBtn = screen.getByTestId('save-schedule-btn');
    fireEvent.click(saveBtn);

    await waitFor(() => {
      expect(dispatchSpy).toHaveBeenCalledWith(
        'upsert_schedule',
        expect.objectContaining({
          action_on_finish: { type: 'sleep' },
        })
      );
    });

    dispatchSpy.mockRestore();
  });

  it('verifies days_of_week index mapping matches 0 = Sun .. 6 = Sat parity', () => {
    expect(DAY_NAMES.map((d) => d.day)).toEqual([0, 1, 2, 3, 4, 5, 6]);
    expect(DAY_NAMES[0]).toEqual({ day: 0, label: 'Sun', full: 'Sunday' });
    expect(DAY_NAMES[1]).toEqual({ day: 1, label: 'Mon', full: 'Monday' });
    expect(DAY_NAMES[2]).toEqual({ day: 2, label: 'Tue', full: 'Tuesday' });
    expect(DAY_NAMES[3]).toEqual({ day: 3, label: 'Wed', full: 'Wednesday' });
    expect(DAY_NAMES[4]).toEqual({ day: 4, label: 'Thu', full: 'Thursday' });
    expect(DAY_NAMES[5]).toEqual({ day: 5, label: 'Fri', full: 'Friday' });
    expect(DAY_NAMES[6]).toEqual({ day: 6, label: 'Sat', full: 'Saturday' });
  });
});
