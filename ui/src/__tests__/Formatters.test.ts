import { describe, it, expect } from 'vitest';
import {
  formatBytes,
  formatSpeed,
  formatEta,
  formatPercent,
  formatDate,
} from '../lib/formatters';

describe('formatters', () => {
  it('formats bytes accurately', () => {
    expect(formatBytes(0)).toBe('0 B');
    expect(formatBytes(1024)).toBe('1 KB');
    expect(formatBytes(1048576)).toBe('1 MB');
    expect(formatBytes(1073741824)).toBe('1 GB');
    expect(formatBytes(5153960960, 2)).toBe('4.8 GB');
    expect(formatBytes(null)).toBe('0 B');
    expect(formatBytes(undefined)).toBe('0 B');
  });

  it('formats speed with /s suffix', () => {
    expect(formatSpeed(0)).toBe('0 B/s');
    expect(formatSpeed(1048576)).toBe('1 MB/s');
    expect(formatSpeed(28450000)).toBe('27.1 MB/s');
  });

  it('formats ETA across intervals', () => {
    expect(formatEta(undefined)).toBe('--');
    expect(formatEta(null)).toBe('--');
    expect(formatEta(0)).toBe('--');
    expect(formatEta(45)).toBe('45s');
    expect(formatEta(130)).toBe('2m 10s');
    expect(formatEta(3665)).toBe('1h 1m');
    expect(formatEta(90000)).toBe('1d 1h');
  });

  it('formats progress percentage accurately', () => {
    expect(formatPercent(0, 100)).toBe(0);
    expect(formatPercent(50, 100)).toBe(50);
    expect(formatPercent(256000000, 367000000)).toBe(69.8);
    expect(formatPercent(100, 0)).toBe(0);
    expect(formatPercent(150, 100)).toBe(100);
  });

  it('formats timestamps cleanly', () => {
    expect(formatDate(0)).toBe('--');
    const now = Date.now();
    expect(formatDate(now)).not.toBe('--');
  });
});
