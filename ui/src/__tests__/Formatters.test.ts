import { describe, it, expect } from 'vitest';
import {
  formatBytes,
  formatSpeed,
  formatEta,
  formatPercent,
  formatDate,
  formatErrorMessage,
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

  describe('formatErrorMessage', () => {
    it('returns empty string for missing or blank error', () => {
      expect(formatErrorMessage()).toBe('');
      expect(formatErrorMessage(null)).toBe('');
      expect(formatErrorMessage('   ')).toBe('');
    });

    it('formats TLS and certificate verification errors', () => {
      expect(
        formatErrorMessage(
          'client error (Connect): invalid peer certificate: UnknownIssuer'
        )
      ).toBe('Certificate not valid for this host');
      expect(
        formatErrorMessage('SSL routines:tls_post_process_server_certificate:certificate verify failed')
      ).toBe('Certificate not valid for this host');
    });

    it('formats DNS and name resolution errors', () => {
      expect(
        formatErrorMessage('failed to lookup address information: No such host is known.')
      ).toBe('Server address could not be found');
      expect(
        formatErrorMessage('getaddrinfo ENOTFOUND api.fluxa.dev')
      ).toBe('Server address could not be found');
      expect(
        formatErrorMessage('dns error / No such host')
      ).toBe('Server address could not be found');
    });

    it('formats timeouts and connection resets', () => {
      expect(formatErrorMessage('operation timed out after 30000ms')).toBe('Connection timed out');
      expect(formatErrorMessage('connection refused by peer: ECONNREFUSED 127.0.0.1:8080')).toBe(
        'Connection refused by server'
      );
      expect(
        formatErrorMessage('tcp connect error: No connection could be made because the target machine actively refused it. ConnectionRefused (os error 10061)')
      ).toBe('Could not connect to server');
    });

    it('formats HTTP status errors (403, 410, 404, etc.)', () => {
      expect(formatErrorMessage('HTTP status client error (403 Forbidden)')).toBe(
        'Access forbidden (403)'
      );
      expect(formatErrorMessage('HTTP 410 Gone: file link expired')).toBe(
        'Download link expired (410)'
      );
      expect(formatErrorMessage('HTTP 404 Not Found')).toBe('File not found on server (404)');
    });

    it('formats disk space and filesystem permission errors', () => {
      expect(formatErrorMessage('There is not enough space on the disk. (os error 112)')).toBe(
        'Disk space full'
      );
      expect(formatErrorMessage('Permission denied: Access is denied. (os error 5)')).toBe(
        'Permission denied writing file'
      );
    });

    it('truncates clean fallback if unknown error message exceeds threshold', () => {
      expect(formatErrorMessage('Unexpected internal worker crash')).toBe('Unexpected internal worker crash');
      const longMsg = 'A'.repeat(80);
      expect(formatErrorMessage(longMsg).length).toBe(50);
      expect(formatErrorMessage(longMsg).endsWith('...')).toBe(true);
    });
  });
});
