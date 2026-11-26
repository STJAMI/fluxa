// @ts-nocheck
import { describe, it, expect } from 'vitest';
import * as fs from 'fs';
import * as path from 'path';
import * as vm from 'vm';

describe('Firefox Extension Classic Script (Non-Module) VM Syntax Validation', () => {
  const extensionDir = path.resolve(__dirname, '../../../extension/firefox');

  const jsFiles = [
    'background/auto-capture.js',
    'background/media-sniffer.js',
    'background/index.js',
    'content/alt-key-tracker.js',
    'content/video-button.js',
    'popup/popup.js',
  ];

  it('compiles every extension JS file using new vm.Script without module syntax errors', () => {
    for (const relPath of jsFiles) {
      const fullPath = path.join(extensionDir, relPath);
      expect(fs.existsSync(fullPath)).toBe(true);

      const code = fs.readFileSync(fullPath, 'utf8');

      // Zero top-level export or import keywords
      expect(code).not.toMatch(/^\s*export\s+/m);
      expect(code).not.toMatch(/^\s*import\s+/m);

      // Compiling via new vm.Script enforces classic (non-module) JS grammar:
      // any 'export' or 'import' causes SyntaxError: Unexpected token 'export'
      expect(() => {
        new vm.Script(code, { filename: relPath });
      }).not.toThrow();
    }
  });

  it('executes auto-capture.js in a clean VM context and defines FluxaAutoCapture on the global object', () => {
    const code = fs.readFileSync(path.join(extensionDir, 'background/auto-capture.js'), 'utf8');
    const sandbox: Record<string, any> = {};
    const context = vm.createContext(sandbox);

    const script = new vm.Script(code, { filename: 'background/auto-capture.js' });
    script.runInContext(context);

    expect(context.FluxaAutoCapture).toBeDefined();
    expect(typeof context.FluxaAutoCapture.shouldCaptureDownload).toBe('function');
    expect(typeof context.FluxaAutoCapture.isDomainExcluded).toBe('function');
    expect(typeof context.FluxaAutoCapture.serializeCookies).toBe('function');
    expect(Array.isArray(context.FluxaAutoCapture.DEFAULT_EXTENSIONS)).toBe(true);
  });

  it('executes media-sniffer.js in a clean VM context and defines FluxaMediaSniffer on the global object', () => {
    const code = fs.readFileSync(path.join(extensionDir, 'background/media-sniffer.js'), 'utf8');
    const sandbox: Record<string, any> = {};
    const context = vm.createContext(sandbox);

    const script = new vm.Script(code, { filename: 'background/media-sniffer.js' });
    script.runInContext(context);

    expect(context.FluxaMediaSniffer).toBeDefined();
    expect(typeof context.FluxaMediaSniffer.isMediaRequest).toBe('function');
    expect(typeof context.FluxaMediaSniffer.classifyMediaType).toBe('function');
    expect(typeof context.FluxaMediaSniffer.resolveMediaTargetForVideo).toBe('function');
    expect(typeof context.FluxaMediaSniffer.isYtdlpSupportedPage).toBe('function');
    expect(typeof context.FluxaMediaSniffer.TabMediaRegistry).toBe('function');

    // Verify TabMediaRegistry caps per-tab media entries at 50
    const registry = new context.FluxaMediaSniffer.TabMediaRegistry();
    for (let i = 0; i < 75; i++) {
      registry.addMedia(42, { url: `https://cdn.example.com/video_${i}.mp4`, mediaType: 'direct' });
    }
    expect(registry.getTabMedia(42).length).toBe(50);
  });

  it('ensures video-button.js contains zero .innerHTML assignments', () => {
    const code = fs.readFileSync(path.join(extensionDir, 'content/video-button.js'), 'utf8');
    expect(code).not.toMatch(/\.innerHTML\b/);
  });
});
