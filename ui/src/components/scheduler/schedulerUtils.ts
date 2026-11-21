export interface NextRunPreviewResult {
  statusText: string;
  isOvernight: boolean;
  isActiveNow: boolean;
}

export const DAY_NAMES = [
  { day: 0, label: 'Sun', full: 'Sunday' },
  { day: 1, label: 'Mon', full: 'Monday' },
  { day: 2, label: 'Tue', full: 'Tuesday' },
  { day: 3, label: 'Wed', full: 'Wednesday' },
  { day: 4, label: 'Thu', full: 'Thursday' },
  { day: 5, label: 'Fri', full: 'Friday' },
  { day: 6, label: 'Sat', full: 'Saturday' },
];

export function parseHHMM(timeStr: string): { hour: number; minute: number } | null {
  const match = timeStr.trim().match(/^(\d{1,2}):(\d{2})$/);
  if (!match) return null;
  const hour = parseInt(match[1], 10);
  const minute = parseInt(match[2], 10);
  if (hour < 0 || hour > 23 || minute < 0 || minute > 59) return null;
  return { hour, minute };
}

export function isOvernightWindow(startTime: string, stopTime?: string | null): boolean {
  if (!stopTime || !stopTime.trim()) return false;
  const start = parseHHMM(startTime);
  const stop = parseHHMM(stopTime);
  if (!start || !stop) return false;
  const startMins = start.hour * 60 + start.minute;
  const stopMins = stop.hour * 60 + stop.minute;
  return startMins > stopMins;
}

export function validateScheduleForm(
  startTime: string,
  stopTime: string | null | undefined,
  daysOfWeek: number[]
): string | null {
  const start = parseHHMM(startTime);
  if (!start) {
    return 'Start time is required and must be in valid HH:MM format (00:00 - 23:59).';
  }

  if (stopTime && stopTime.trim()) {
    const stop = parseHHMM(stopTime);
    if (!stop) {
      return 'Stop time must be in valid HH:MM format (00:00 - 23:59).';
    }
    if (start.hour === stop.hour && start.minute === stop.minute) {
      return 'Start time and stop time cannot be identical.';
    }
  }

  if (!daysOfWeek || daysOfWeek.length === 0) {
    return 'Select at least one day of the week for the schedule.';
  }

  return null;
}

export function computeNextRunPreview(
  startTime: string,
  stopTime: string | null | undefined,
  daysOfWeek: number[],
  enabled: boolean,
  now: Date = new Date()
): NextRunPreviewResult {
  if (!enabled) {
    return {
      statusText: 'Schedule disabled',
      isOvernight: false,
      isActiveNow: false,
    };
  }

  const start = parseHHMM(startTime);
  if (!start || daysOfWeek.length === 0) {
    return {
      statusText: 'Incomplete schedule settings',
      isOvernight: false,
      isActiveNow: false,
    };
  }

  const isOvernight = isOvernightWindow(startTime, stopTime);
  const stop = stopTime && stopTime.trim() ? parseHHMM(stopTime) : null;

  const currentDay = now.getDay(); // 0 = Sunday .. 6 = Saturday
  const currentMins = now.getHours() * 60 + now.getMinutes();
  const startMins = start.hour * 60 + start.minute;
  const stopMins = stop ? stop.hour * 60 + stop.minute : null;

  // Check if currently active
  let isActiveNow = false;
  if (stopMins !== null) {
    if (!isOvernight) {
      // Same-day window (e.g. 14:00 to 18:00)
      if (daysOfWeek.includes(currentDay) && currentMins >= startMins && currentMins < stopMins) {
        isActiveNow = true;
      }
    } else {
      // Overnight window (e.g. 23:00 to 06:00)
      // Active if currentDay in daysOfWeek and past startMins
      if (daysOfWeek.includes(currentDay) && currentMins >= startMins) {
        isActiveNow = true;
      } else {
        // Or previous day in daysOfWeek and currentMins before stopMins
        const prevDay = (currentDay + 6) % 7;
        if (daysOfWeek.includes(prevDay) && currentMins < stopMins) {
          isActiveNow = true;
        }
      }
    }
  } else {
    if (daysOfWeek.includes(currentDay) && currentMins === startMins) {
      isActiveNow = true;
    }
  }

  if (isActiveNow) {
    return {
      statusText: stopTime ? `Active now until ${stopTime}` : `Active now (started at ${startTime})`,
      isOvernight,
      isActiveNow: true,
    };
  }

  // Calculate next run date/time
  // Search up to 8 days in the future
  for (let offset = 0; offset <= 7; offset++) {
    const checkDay = (currentDay + offset) % 7;
    if (daysOfWeek.includes(checkDay)) {
      if (offset === 0 && currentMins < startMins) {
        // Today, later
        const diffMins = startMins - currentMins;
        const diffHours = Math.floor(diffMins / 60);
        const remMins = diffMins % 60;
        const inStr = diffHours > 0 ? `in ${diffHours}h ${remMins}m` : `in ${remMins}m`;
        return {
          statusText: `Next run: Today at ${startTime} (${inStr})`,
          isOvernight,
          isActiveNow: false,
        };
      } else if (offset === 1) {
        return {
          statusText: `Next run: Tomorrow at ${startTime}`,
          isOvernight,
          isActiveNow: false,
        };
      } else if (offset > 1) {
        const dayLabel = DAY_NAMES.find((d) => d.day === checkDay)?.full || `Day ${checkDay}`;
        return {
          statusText: `Next run: ${dayLabel} at ${startTime}`,
          isOvernight,
          isActiveNow: false,
        };
      }
    }
  }

  return {
    statusText: `Next run: at ${startTime}`,
    isOvernight,
    isActiveNow: false,
  };
}
