import { test, expect } from '@playwright/test';
import AxeBuilder from '@axe-core/playwright';

test.describe('Queues, Scheduler and Post-Actions (Phase C)', () => {
  test.beforeEach(async ({ page }) => {
    await page.goto('/');
    await expect(page.locator('header')).toBeVisible();
  });

  test('passes axe accessibility audit on new dialogs in both dark and light themes', async ({ page }) => {
    // Open scheduler modal
    const schedulerBtn = page.locator('[data-testid="sidebar-scheduler-row"]');
    await schedulerBtn.click();
    const modal = page.getByRole('dialog', { name: /Download Scheduler/i });
    await expect(modal).toBeVisible();
    await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));

    // 1. Dark theme modal audit
    const darkModalAudit = await new AxeBuilder({ page }).include('[role="dialog"]').analyze();
    expect(darkModalAudit.violations).toEqual([]);

    // 2. Light theme modal audit
    await page.evaluate(() => {
      document.documentElement.dataset.theme = 'light';
    });
    await expect(page.locator('html')).toHaveAttribute('data-theme', 'light');
    await page.locator('[role="dialog"]').evaluate(async (el) => {
      const anims = el
        .getAnimations({ subtree: true })
        .filter((a) => a.effect?.getTiming().iterations !== Infinity);
      await Promise.all(anims.map((a) => a.finished.catch(() => {})));
    });
    const lightModalAudit = await new AxeBuilder({ page }).include('[role="dialog"]').analyze();
    expect(lightModalAudit.violations).toEqual([]);

    await page.keyboard.press('Escape');
    await expect(modal).not.toBeVisible();
  });

  test('creates a new queue and starts/stops it', async ({ page }) => {
    // Open create queue dialog from sidebar
    const createBtn = page.locator('[data-testid="create-queue-btn"]');
    await expect(createBtn).toBeVisible();
    await createBtn.click();

    const dialog = page.locator('[data-testid="queue-dialog"]');
    await expect(dialog).toBeVisible();

    // Fill queue name
    const nameInput = page.locator('[data-testid="queue-name-input"]');
    await nameInput.fill('Offpeak Queue');
    await page.locator('[data-testid="save-queue-btn"]').click();

    await expect(dialog).not.toBeVisible();

    // Verify it appears in sidebar navigation and click it
    const queueNav = page.locator('button[title="Offpeak Queue"]');
    await expect(queueNav).toBeVisible();
    await queueNav.click();

    // Verify QueueHeader rendered
    const header = page.locator('[data-testid="queue-header"]');
    await expect(header).toBeVisible();
    await expect(header).toContainText('Offpeak Queue');

    // State badge starts at Idle
    const stateBadge = page.locator('[data-testid="queue-state-badge"]');
    await expect(stateBadge).toContainText('Idle');

    // Click Start Queue and verify state flips to Running
    await page.locator('[data-testid="start-queue-btn"]').click();
    await expect(stateBadge).toContainText('Running');

    // Click Stop Queue and verify state returns to Idle
    await page.locator('[data-testid="stop-queue-btn"]').click();
    await expect(stateBadge).toContainText('Idle');
  });

  test('validates schedule form with start == stop error', async ({ page }) => {
    // Open scheduler modal from sidebar
    const schedulerBtn = page.locator('[data-testid="sidebar-scheduler-row"]');
    await expect(schedulerBtn).toBeVisible();
    await schedulerBtn.click();

    const modal = page.getByRole('dialog', { name: /Download Scheduler/i });
    await expect(modal).toBeVisible();

    // Enable schedule
    const toggle = page.locator('[data-testid="schedule-enable-toggle"]');
    if (!(await toggle.isChecked())) {
      await page.locator('label:has([data-testid="schedule-enable-toggle"])').click();
    }
    await expect(toggle).toBeChecked();

    // Ensure stop time window checkbox is checked via normal user interaction
    const limitWindow = page.getByLabel('Limit schedule window');
    if (!(await limitWindow.isChecked())) {
      await limitWindow.check();
    }
    await expect(limitWindow).toBeChecked();

    // Set identical start and stop time
    const startInput = page.locator('[data-testid="sched-start-time-input"]');
    const stopInput = page.locator('[data-testid="sched-stop-time-input"]');
    await startInput.fill('15:30');
    await stopInput.fill('15:30');

    // Click Save Schedule
    await page.locator('[data-testid="save-schedule-btn"]').click();

    // Verify error message
    const errorMsg = page.locator('[data-testid="schedule-error-message"]');
    await expect(errorMsg).toBeVisible();
    await expect(errorMsg).toContainText('Start time and stop time cannot be identical');

    // Press Escape to close modal
    await page.keyboard.press('Escape');
    await expect(modal).not.toBeVisible();
  });

  test('triggers post-action countdown and allows cancelling it', async ({ page }) => {
    // Trigger countdown via store action on window.__fluxaStore
    await page.evaluate(async () => {
      const store = (window as any).__fluxaStore;
      if (store) {
        await store.getState().triggerFinishAction({ type: 'sleep' }, 60);
      }
    });

    // Alertdialog must appear with 60s (or 59s if 1s tick just fired) countdown
    const countdownDialog = page.getByRole('alertdialog');
    await expect(countdownDialog).toBeVisible();
    await expect(page.locator('[data-testid="countdown-seconds-display"]')).toHaveText(/^(60|59)s$/);
    await expect(countdownDialog).toContainText('Sleep computer');

    // Click Cancel Action button
    const cancelBtn = page.locator('[data-testid="cancel-countdown-btn"]');
    await expect(cancelBtn).toBeVisible();
    await cancelBtn.click();

    // Dialog must dismiss
    await expect(countdownDialog).not.toBeVisible();
  });
});
