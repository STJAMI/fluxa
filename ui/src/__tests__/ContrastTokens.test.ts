import { describe, it, expect } from 'vitest';
import fs from 'node:fs';
import path from 'node:path';

function sRGBtoLin(c: number): number {
  c = c / 255;
  return c <= 0.04045 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4);
}

function getLuminance(r: number, g: number, b: number): number {
  return 0.2126 * sRGBtoLin(r) + 0.7152 * sRGBtoLin(g) + 0.0722 * sRGBtoLin(b);
}

function getContrast(rgb1: [number, number, number], rgb2: [number, number, number]): number {
  const l1 = getLuminance(rgb1[0], rgb1[1], rgb1[2]);
  const l2 = getLuminance(rgb2[0], rgb2[1], rgb2[2]);
  return (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05);
}

function composite(topRgba: [number, number, number, number], botRgb: [number, number, number]): [number, number, number] {
  const a = topRgba[3];
  return [
    Math.round((1 - a) * botRgb[0] + a * topRgba[0]),
    Math.round((1 - a) * botRgb[1] + a * topRgba[1]),
    Math.round((1 - a) * botRgb[2] + a * topRgba[2]),
  ];
}

function parseHex(hex: string): [number, number, number] {
  const clean = hex.replace('#', '').trim();
  const num = parseInt(clean, 16);
  return [(num >> 16) & 255, (num >> 8) & 255, num & 255];
}

function parseRgba(str: string): [number, number, number, number] {
  const match = str.match(/rgba?\(\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)\s*(?:,\s*([\d.]+)\s*)?\)/);
  if (!match) throw new Error(`Invalid color string: ${str}`);
  return [
    parseInt(match[1], 10),
    parseInt(match[2], 10),
    parseInt(match[3], 10),
    match[4] !== undefined ? parseFloat(match[4]) : 1,
  ];
}

function parseTokens(cssContent: string) {
  const darkBlock = cssContent.match(/:root(?:,\s*:root\[data-theme="dark"\])?\s*\{([\s\S]*?)\}/)?.[1] || '';
  const lightBlock = cssContent.match(/:root\[data-theme="light"\]\s*\{([\s\S]*?)\}/)?.[1] || '';

  const extract = (block: string, varName: string) => {
    const m = block.match(new RegExp(`${varName}:\\s*([^;]+);`));
    return m ? m[1].trim() : '';
  };

  return {
    dark: {
      surface: parseRgba(extract(darkBlock, '--glass-surface')),
      surfaceElevated: parseRgba(extract(darkBlock, '--glass-surface-elevated')),
      textPrimary: parseHex(extract(darkBlock, '--text-primary')),
      textSecondary: parseHex(extract(darkBlock, '--text-secondary')),
      textMuted: parseHex(extract(darkBlock, '--text-muted')),
    },
    light: {
      surface: parseRgba(extract(lightBlock, '--glass-surface')),
      surfaceElevated: parseRgba(extract(lightBlock, '--glass-surface-elevated')),
      textPrimary: parseHex(extract(lightBlock, '--text-primary')),
      textSecondary: parseHex(extract(lightBlock, '--text-secondary')),
      textMuted: parseHex(extract(lightBlock, '--text-muted')),
    },
  };
}

describe('WCAG AA Contrast Verification on Glass Surfaces', () => {
  const tokensPath = path.resolve(__dirname, '../styles/tokens.css');
  const tokensCss = fs.readFileSync(tokensPath, 'utf8');
  const tokens = parseTokens(tokensCss);

  const backdrops: Array<[string, [number, number, number]]> = [
    ['Pure White Backdrop', [255, 255, 255]],
    ['Pure Black Backdrop', [0, 0, 0]],
  ];

  it('Dark theme text meets WCAG AA across worst-case backdrops', () => {
    const { surface, textPrimary, textSecondary, textMuted } = tokens.dark;

    for (const [name, bd] of backdrops) {
      const comp = composite(surface, bd);

      const priContrast = getContrast(textPrimary, comp);
      const secContrast = getContrast(textSecondary, comp);
      const mutContrast = getContrast(textMuted, comp);

      // Normal text requires 4.5:1
      expect(
        priContrast,
        `Dark theme text-primary on ${name} must meet WCAG AA (got ${priContrast.toFixed(2)})`
      ).toBeGreaterThanOrEqual(4.5);

      expect(
        secContrast,
        `Dark theme text-secondary on ${name} must meet WCAG AA (got ${secContrast.toFixed(2)})`
      ).toBeGreaterThanOrEqual(4.5);

      // Icons and large/subtle UI elements require 3:1
      expect(
        mutContrast,
        `Dark theme text-muted on ${name} must meet 3:1 (got ${mutContrast.toFixed(2)})`
      ).toBeGreaterThanOrEqual(3.0);
    }
  });

  it('Light theme text meets WCAG AA across worst-case backdrops', () => {
    const { surface, textPrimary, textSecondary, textMuted } = tokens.light;

    for (const [name, bd] of backdrops) {
      const comp = composite(surface, bd);

      const priContrast = getContrast(textPrimary, comp);
      const secContrast = getContrast(textSecondary, comp);
      const mutContrast = getContrast(textMuted, comp);

      expect(
        priContrast,
        `Light theme text-primary on ${name} must meet WCAG AA (got ${priContrast.toFixed(2)})`
      ).toBeGreaterThanOrEqual(4.5);

      expect(
        secContrast,
        `Light theme text-secondary on ${name} must meet WCAG AA (got ${secContrast.toFixed(2)})`
      ).toBeGreaterThanOrEqual(4.5);

      expect(
        mutContrast,
        `Light theme text-muted on ${name} must meet 3:1 (got ${mutContrast.toFixed(2)})`
      ).toBeGreaterThanOrEqual(3.0);
    }
  });

  it('uses Chromium 109 compatible CSS (zero color-mix in styles, Tailwind config, or built CSS)', () => {
    const tailwindConfigPath = path.resolve(__dirname, '../../tailwind.config.js');
    const indexCssPath = path.resolve(__dirname, '../styles/index.css');
    const tailwindConfig = fs.readFileSync(tailwindConfigPath, 'utf8');
    const indexCss = fs.readFileSync(indexCssPath, 'utf8');

    expect(tailwindConfig).not.toMatch(/color-mix\(/i);
    expect(tokensCss).not.toMatch(/color-mix\(/i);
    expect(indexCss).not.toMatch(/color-mix\(/i);

    const distAssetsDir = path.resolve(__dirname, '../../dist/assets');
    if (fs.existsSync(distAssetsDir)) {
      const cssFiles = fs.readdirSync(distAssetsDir).filter((f) => f.endsWith('.css'));
      for (const cssFile of cssFiles) {
        const compiled = fs.readFileSync(path.join(distAssetsDir, cssFile), 'utf8');
        expect(compiled, `${cssFile} must not emit Chromium 111+ color-mix()`).not.toMatch(/color-mix\(/i);
      }
    }
  });
});
