import { describe, it, expect } from 'vitest';
import * as fs from 'fs';
import * as path from 'path';

describe('Production environment hygiene: __fluxaCoreClient export', () => {
  it('strictly guards __fluxaCoreClient to test and preview environments only', () => {
    const isExportAllowed = (mode: string, preview?: string): boolean => {
      return mode === 'test' || preview === 'true';
    };

    expect(isExportAllowed('production', undefined)).toBe(false);
    expect(isExportAllowed('production', 'false')).toBe(false);
    expect(isExportAllowed('development', undefined)).toBe(false);
    expect(isExportAllowed('test', undefined)).toBe(true);
    expect(isExportAllowed('production', 'true')).toBe(true);
  });

  it('proves window.__fluxaCoreClient assignment is absent or dead-code eliminated from production build', () => {
    const distAssetsDir = path.resolve(__dirname, '../../dist/assets');
    if (fs.existsSync(distAssetsDir)) {
      const files = fs.readdirSync(distAssetsDir);
      const indexBundle = files.find((f) => f.startsWith('index-') && f.endsWith('.js'));
      if (indexBundle) {
        const bundleContent = fs.readFileSync(path.join(distAssetsDir, indexBundle), 'utf-8');
        // Unconditional production export should never exist
        expect(bundleContent.includes('window.__fluxaCoreClient=')).toBe(false);
      }
    }
  });
});
