import { test, expect } from '@playwright/test';
import AxeBuilder from '@axe-core/playwright';

test.describe('Fluxa Desktop UI', () => {
  test.beforeEach(async ({ page }) => {
    await page.goto('/');
    await expect(page.locator('header')).toBeVisible();
  });

  test('loads application shell and renders initial downloads with hidden h1', async ({ page }) => {
    // Accessible h1 must exist
    const heading = page.locator('h1.sr-only');
    await expect(heading).toHaveText('Fluxa Download Manager');

    // Branding and initial items
    await expect(page.getByText('Fluxa').first()).toBeVisible();
    await expect(page.getByText('Add URL')).toBeVisible();
    await expect(page.locator('[data-testid="download-row-dl-ubuntu-2404"]')).toBeVisible();
  });

  test('adds a new download via Add URL dialog', async ({ page }) => {
    await page.getByRole('button', { name: 'Add URL' }).click();
    const dialog = page.locator('[data-testid="add-download-dialog"]');
    await expect(dialog).toBeVisible();

    const urlInput = page.getByPlaceholder(/https:\/\/example.com/i);
    await urlInput.fill('https://cdn.example.org/releases/test-package-1.0.zip');

    await page.getByRole('button', { name: /inspect/i }).click();
    await page.getByRole('button', { name: 'Download Now' }).click();

    await expect(dialog).not.toBeVisible();
    await expect(page.getByText('test-package-1.0.zip')).toBeVisible();
  });

  test('pauses and resumes a download using data-testid selectors without guards', async ({ page }) => {
    const row = page.locator('[data-testid="download-row-dl-ubuntu-2404"]');
    await expect(row).toBeVisible();

    // Hover row and click pause button
    await row.hover();
    const pauseBtn = row.locator('[data-testid="pause-button"]');
    await expect(pauseBtn).toBeVisible();
    await pauseBtn.click();

    // Assert status badge updates to Paused
    const statusBadge = row.locator('[data-testid="status-badge"]');
    await expect(statusBadge).toContainText('Paused');

    // Hover row and click resume button
    await row.hover();
    const resumeBtn = row.locator('[data-testid="resume-button"]');
    await expect(resumeBtn).toBeVisible();
    await resumeBtn.click();

    // Assert status badge updates to downloading (shows speed/ETA)
    await expect(statusBadge).not.toContainText('Paused');
  });

  test('opens and navigates all tabs in the details drawer using data-testid', async ({ page }) => {
    const row = page.locator('[data-testid="download-row-dl-ubuntu-2404"]');
    await row.hover();
    const detailsBtn = row.locator('[data-testid="details-button"]');
    await expect(detailsBtn).toBeVisible();
    await detailsBtn.click();

    const drawer = page.locator('[data-testid="detail-drawer"]');
    await expect(drawer).toBeVisible();

    // Tab 1: Overview
    await drawer.locator('[data-testid="tab-overview"]').click();
    await expect(drawer.getByText(/overall progress/i)).toBeVisible();

    // Tab 2: Segments
    await drawer.locator('[data-testid="tab-segments"]').click();
    await expect(drawer.getByText(/connection segments/i)).toBeVisible();

    // Tab 3: Headers
    await drawer.locator('[data-testid="tab-headers"]').click();
    await expect(drawer.getByText(/server response headers/i)).toBeVisible();

    // Tab 4: Verify / Checksum
    await drawer.locator('[data-testid="tab-checksum"]').click();
    await expect(drawer.getByText(/cryptographic integrity/i)).toBeVisible();

    // Tab 5: Meta / Notes
    await drawer.locator('[data-testid="tab-meta"]').click();
    await expect(drawer.getByText(/organization & notes/i)).toBeVisible();

    // Close drawer
    const closeBtn = drawer.locator('[data-testid="close-drawer-button"]');
    await expect(closeBtn).toBeVisible();
    await closeBtn.click();
    await expect(drawer).not.toBeVisible();
  });

  test('closes UI layers on Escape in strict priority order', async ({ page }) => {
    const row = page.locator('[data-testid="download-row-dl-ubuntu-2404"]');

    // 1. Context menu closes on Escape
    await row.click({ button: 'right' });
    const contextMenu = page.locator('[data-testid="context-menu"]');
    await expect(contextMenu).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(contextMenu).not.toBeVisible();

    // 2. Add Download dialog closes on Escape even when input is focused
    await page.getByRole('button', { name: 'Add URL' }).click();
    const addDialog = page.locator('[data-testid="add-download-dialog"]');
    await expect(addDialog).toBeVisible();
    const input = page.getByPlaceholder(/https:\/\/example.com/i);
    await input.focus();
    await page.keyboard.press('Escape');
    await expect(addDialog).not.toBeVisible();

    // 3. Settings modal closes on Escape
    await page.locator('[data-testid="settings-button"]').click();
    const settingsModal = page.locator('[data-testid="settings-modal"]');
    await expect(settingsModal).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(settingsModal).not.toBeVisible();

    // 4. Detail drawer closes on Escape
    await row.hover();
    await row.locator('[data-testid="details-button"]').click();
    const drawer = page.locator('[data-testid="detail-drawer"]');
    await expect(drawer).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(drawer).not.toBeVisible();

    // 5. Priority order: when both drawer and dialog are open, first Escape closes dialog, second closes drawer
    await row.hover();
    await row.locator('[data-testid="details-button"]').click();
    await expect(drawer).toBeVisible();

    await page.keyboard.press('Control+n');
    await expect(addDialog).toBeVisible();

    // First Escape closes dialog
    await page.keyboard.press('Escape');
    await expect(addDialog).not.toBeVisible();
    await expect(drawer).toBeVisible();

    // Second Escape closes drawer
    await page.keyboard.press('Escape');
    await expect(drawer).not.toBeVisible();
  });

  test('passes automated accessibility audit with axe-core including color-contrast', async ({ page }) => {
    const results = await new AxeBuilder({ page }).analyze();
    expect(results.violations).toEqual([]);
  });

  test('scrolls 1,000 virtualized downloads with p95 frame time <= 20ms', async ({ page }) => {
    await page.waitForFunction(() => (window as any).__fluxaStore?.getState()?.initialized === true);

    // Populate store with 1,000 items (20 active downloading at 5 Hz)
    await page.evaluate(() => {
      const store = (window as any).__fluxaStore;
      if (!store) throw new Error('Store not available on window');

      const downloads: Record<string, any> = {};
      const downloadIds: string[] = [];

      for (let i = 0; i < 1000; i++) {
        const id = `dl-perf-${i}`;
        downloadIds.push(id);
        downloads[id] = {
          id,
          url: `https://dist.example.org/packages/file-${i}.zip`,
          final_url: `https://dist.example.org/packages/file-${i}.zip`,
          mirrors: [],
          file_name: `file-${i.toString().padStart(4, '0')}.zip`,
          dir: 'C:\\Users\\Bench\\Downloads',
          size: 150_000_000,
          downloaded: i < 20 ? 30_000_000 : 150_000_000,
          status: i < 20 ? 'downloading' : 'completed',
          kind: 'https',
          mode: 'segmented',
          category_id: 'cat-compressed',
          queue_id: null,
          max_connections: 4,
          speed_limit_bps: null,
          speed_bps: i < 20 ? 8_000_000 : 0,
          error: null,
          created_at: Date.now() - i * 5000,
          headers: {},
          segments: [],
          post_action: { type: 'none' },
          tags: [],
          rating: 0,
          notes: '',
        };
      }

      store.setState({
        downloads,
        downloadIds,
        activeCount: 20,
        sidebarCounts: {
          all: 1000,
          downloading: 20,
          queued: 0,
          completed: 980,
          failed: 0,
          categoryCounts: { 'cat-compressed': 1000 },
        },
      });
    });

    // Wait for virtual list to mount items and layout to settle
    await expect(page.locator('[data-testid="download-row-dl-perf-0"]')).toBeVisible();
    await page.waitForTimeout(600);

    // Drive scrolling from inside the rAF loop so the frame budget includes
    // the actual scroll→virtualizer→React→paint work.
    const metrics = await page.evaluate(() => new Promise<{
      avgMs: number; p95Ms: number; fps: number; samples: number; droppedFrames: number;
    }>((resolve) => {
      const container = (document.querySelector('[data-testid="virtual-download-list"]') ||
        document.querySelector('main .overflow-y-auto')) as HTMLElement;
      if (!container) throw new Error('Virtualized scroll container not found');

      let scrollEventCount = 0;
      container.addEventListener('scroll', () => {
        scrollEventCount++;
      });

      const frameDeltas: number[] = [];
      const durationMs = 3000;
      const maxScroll = Math.max(1000, container.scrollHeight - container.clientHeight);
      let pos = 0;
      let lastTime = 0;
      let startTime = 0;
      let maxJsTime = 0;
      let totalJsTime = 0;
      let jsSamples = 0;

      const frame = (now: number) => {
        if (lastTime === 0) {
          lastTime = now;
          startTime = now;
          requestAnimationFrame(frame);
          return;
        }

        const delta = now - lastTime;
        lastTime = now;
        frameDeltas.push(delta);

        const jsStart = performance.now();
        if (now - startTime < durationMs) {
          pos = (pos + 80) % maxScroll;
          container.scrollTop = pos;
          const jsElapsed = performance.now() - jsStart;
          if (jsElapsed > maxJsTime) maxJsTime = jsElapsed;
          totalJsTime += jsElapsed;
          jsSamples++;
          requestAnimationFrame(frame);
        } else {
          // Discard warmup frames
          const samples = frameDeltas.slice(5).sort((a, b) => a - b);
          const sum = samples.reduce((acc, t) => acc + t, 0);
          const avg = samples.length > 0 ? sum / samples.length : 16.6;
          const p95 = samples.length > 0 ? samples[Math.floor(samples.length * 0.95)] : 16.6;
          const droppedFrames = samples.filter((t) => t > 20).length;
          const fps = avg > 0 ? 1000 / avg : 60;

          resolve({
            avgMs: Number(avg.toFixed(2)),
            p95Ms: Number(p95.toFixed(2)),
            fps: Number(fps.toFixed(1)),
            samples: samples.length,
            droppedFrames,
          });
        }
      };

      requestAnimationFrame(frame);
    }));

    console.log(
      `[1000-Row Scroll Test] Avg: ${metrics.avgMs} ms | p95: ${metrics.p95Ms} ms | FPS: ${metrics.fps} | Dropped (>20ms): ${metrics.droppedFrames}/${metrics.samples}`
    );

    // p95 frame time must stay ≤ 20 ms (50+ FPS) even in headless Chromium.
    // If this fails, fix the app (per-row selectors, no backdrop-filter on rows,
    // rAF-batched store updates, canvas segment map) — do NOT raise this number.
    expect(metrics.p95Ms).toBeLessThanOrEqual(20);
  });

  test('visual regression: captures pixel-perfect screenshots across dark and light themes', async ({ page }) => {
    // 1. Dark theme main window
    await expect(page).toHaveScreenshot('main-window-dark.png', { maxDiffPixelRatio: 0.01 });

    // Element-level screenshots: list row & progress bar + segment lanes (dark)
    const row = page.locator('[data-testid="download-row-dl-ubuntu-2404"]');
    await expect(row).toBeVisible();
    await expect(row).toHaveScreenshot('download-row-dark.png', { maxDiffPixelRatio: 0.01 });
    const progressSegments = row.locator('[data-testid="download-progress-segments"]');
    await expect(progressSegments).toHaveScreenshot('progress-segments-dark.png', { maxDiffPixelRatio: 0.01 });

    // 2. Dark theme Add dialog
    await page.keyboard.press('Control+n');
    const dialog = page.locator('[data-testid="add-download-dialog"]');
    await expect(dialog).toBeVisible();
    await expect(page).toHaveScreenshot('add-dialog-dark.png', { maxDiffPixelRatio: 0.01 });
    await page.keyboard.press('Escape');
    await expect(dialog).not.toBeVisible();

    // 3. Dark theme Detail drawer
    await row.hover();
    await row.locator('[data-testid="details-button"]').click();
    const drawer = page.locator('[data-testid="detail-drawer"]');
    await expect(drawer).toBeVisible();
    await expect(page).toHaveScreenshot('detail-drawer-dark.png', { maxDiffPixelRatio: 0.01 });
    // Element-level screenshot: detail drawer
    await expect(drawer).toHaveScreenshot('detail-drawer-element-dark.png', { maxDiffPixelRatio: 0.01 });
    await page.keyboard.press('Escape');
    await expect(drawer).not.toBeVisible();

    // Switch to Light theme
    const themeBtn = page.locator('button[title*="theme"]');
    await themeBtn.click();
    await expect(page.locator('html')).toHaveAttribute('data-theme', 'light');

    // 4. Light theme main window
    await expect(page).toHaveScreenshot('main-window-light.png', { maxDiffPixelRatio: 0.01 });

    // Element-level screenshots: list row & progress bar + segment lanes (light)
    await expect(row).toHaveScreenshot('download-row-light.png', { maxDiffPixelRatio: 0.01 });
    await expect(progressSegments).toHaveScreenshot('progress-segments-light.png', { maxDiffPixelRatio: 0.01 });

    // 5. Light theme Add dialog
    await page.keyboard.press('Control+n');
    await expect(dialog).toBeVisible();
    await expect(page).toHaveScreenshot('add-dialog-light.png', { maxDiffPixelRatio: 0.01 });
    await page.keyboard.press('Escape');
    await expect(dialog).not.toBeVisible();

    // 6. Light theme Detail drawer
    await row.hover();
    await row.locator('[data-testid="details-button"]').click();
    await expect(drawer).toBeVisible();
    await expect(page).toHaveScreenshot('detail-drawer-light.png', { maxDiffPixelRatio: 0.01 });
    // Element-level screenshot: detail drawer
    await expect(drawer).toHaveScreenshot('detail-drawer-element-light.png', { maxDiffPixelRatio: 0.01 });
    await page.keyboard.press('Escape');
    await expect(drawer).not.toBeVisible();
  });
});
