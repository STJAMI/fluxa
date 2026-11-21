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

    // Element-level screenshot: sidebar logo (light)
    const sidebarLogo = page.locator('[data-testid="sidebar-logo"]');
    await expect(sidebarLogo).toBeVisible();
    await expect(sidebarLogo).toHaveScreenshot('sidebar-logo-light.png', { maxDiffPixelRatio: 0.01 });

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

  test('clicks every sidebar item with 20 active downloads mock without errors or empty view', async ({ page }) => {
    const consoleErrors: string[] = [];
    page.on('console', (msg) => {
      if (msg.type() === 'error' || msg.text().includes('Maximum update depth exceeded')) {
        consoleErrors.push(msg.text());
      }
    });

    await page.waitForFunction(() => (window as any).__fluxaStore?.getState()?.initialized === true);

    await page.evaluate(() => {
      const store = (window as any).__fluxaStore;
      const downloads: Record<string, any> = {};
      const downloadIds: string[] = [];

      for (let i = 0; i < 20; i++) {
        const id = `dl-active-${i}`;
        downloadIds.push(id);
        downloads[id] = {
          id,
          url: `https://example.com/file-${i}.zip`,
          final_url: `https://example.com/file-${i}.zip`,
          mirrors: [],
          file_name: `file-${i}.zip`,
          dir: 'C:\\Downloads',
          size: 100_000_000,
          downloaded: 10_000_000 + i * 1_000_000,
          status: 'downloading',
          kind: 'https',
          mode: 'segmented',
          category_id: i % 2 === 0 ? 'cat-compressed' : 'cat-programs',
          queue_id: 'queue-main',
          max_connections: 4,
          speed_limit_bps: null,
          speed_bps: 2_000_000,
          error: null,
          created_at: Date.now() - i * 1000,
          headers: {},
          segments: [],
          post_action: { type: 'none' },
          tags: [],
          rating: 0,
          notes: '',
          revision: 1,
        };
      }

      const extra = [
        { id: 'dl-q1', status: 'queued', category_id: 'cat-compressed', queue_id: 'queue-main', file_name: 'queued.zip' },
        { id: 'dl-c1', status: 'completed', category_id: 'cat-compressed', queue_id: null, file_name: 'done.zip' },
        { id: 'dl-f1', status: 'failed', category_id: 'cat-video', queue_id: null, file_name: 'fail.mp4', error: 'Network timeout' },
      ];
      for (const e of extra) {
        downloadIds.push(e.id);
        downloads[e.id] = {
          id: e.id,
          url: `https://example.com/${e.file_name}`,
          final_url: `https://example.com/${e.file_name}`,
          mirrors: [],
          file_name: e.file_name,
          dir: 'C:\\Downloads',
          size: 50_000_000,
          downloaded: e.status === 'completed' ? 50_000_000 : 0,
          status: e.status,
          kind: 'https',
          mode: 'segmented',
          category_id: e.category_id,
          queue_id: e.queue_id,
          max_connections: 4,
          speed_limit_bps: null,
          speed_bps: 0,
          error: (e as any).error || null,
          created_at: Date.now(),
          headers: {},
          segments: [],
          post_action: { type: 'none' },
          tags: [],
          rating: 0,
          notes: '',
          revision: 1,
        };
      }

      store.setState({
        downloads,
        downloadIds,
        activeCount: 20,
      });

      const client = (window as any).__fluxaCoreClient;
      if (client && client.getSnapshot) {
        const snap = client.getSnapshot();
        if (snap) {
          snap.downloads = Object.values(downloads);
        }
      }
    });

    const sidebarFilters = [
      'All Downloads',
      'Downloading',
      'Queued',
      'Completed',
      'Failed',
      'Compressed',
      'Programs',
      'Main Queue',
    ];

    for (const filterName of sidebarFilters) {
      const btn = page.locator(`button[title="${filterName}"]`);
      if (await btn.isVisible()) {
        await btn.click();
        await page.waitForTimeout(100);

        const errorBoundary = page.locator('[data-testid="download-list-error-boundary"]');
        await expect(errorBoundary).not.toBeVisible();

        const hasListOrEmpty = await page.evaluate(() => {
          const hasVirtualList = !!document.querySelector('[data-testid="virtual-download-list"]');
          const hasEmpty =
            document.body.innerText.includes('No downloads in this view') ||
            document.body.innerText.includes('No matching downloads');
          return hasVirtualList || hasEmpty;
        });
        expect(hasListOrEmpty).toBe(true);
      }
    }

    const badErrors = consoleErrors.filter((e) => e.includes('Maximum update depth exceeded'));
    expect(badErrors).toEqual([]);
  });

  test('progress metadata row does not wrap and maintains non-zero separation when Detail Drawer is open', async ({ page }) => {
    const completedRow = page.locator('[data-testid="download-row-dl-wallpaper-aurora"]');
    await expect(completedRow).toBeVisible();
    await completedRow.hover();
    await completedRow.locator('[data-testid="details-button"]').click();
    const drawer = page.locator('[data-testid="detail-drawer"]');
    await expect(drawer).toBeVisible();

    const progressSegments = completedRow.locator('[data-testid="download-progress-segments"]');
    const percentEl = progressSegments.locator('span').first();
    const sizeEl = progressSegments.locator('span').nth(1);

    await expect(percentEl).toHaveCSS('white-space', 'nowrap');
    await expect(sizeEl).toHaveCSS('white-space', 'nowrap');

    const percentBox = await percentEl.boundingBox();
    const sizeBox = await sizeEl.boundingBox();
    expect(percentBox).not.toBeNull();
    expect(sizeBox).not.toBeNull();

    // Height must be single-line (under 20px)
    expect(sizeBox!.height).toBeLessThan(20);
    // Size element must be to the right of percentage element with at least 4px separation
    expect(sizeBox!.x).toBeGreaterThan(percentBox!.x + percentBox!.width);
    const gap = sizeBox!.x - (percentBox!.x + percentBox!.width);
    expect(gap).toBeGreaterThanOrEqual(4);
  });
});
