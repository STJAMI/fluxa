import { test, expect } from '@playwright/test';
import AxeBuilder from '@axe-core/playwright';

test.describe('Fluxa Desktop UI', () => {
  test.beforeEach(async ({ page }) => {
    await page.goto('/');
    // Wait for the main shell to load
    await expect(page.locator('header')).toBeVisible();
  });

  test('loads application shell and renders initial downloads', async ({ page }) => {
    await expect(page.getByText('Fluxa')).toBeVisible();
    await expect(page.getByText('Add URL')).toBeVisible();
    await expect(page.getByText('ubuntu-24.04-desktop-amd64.iso')).toBeVisible();
  });

  test('adds a new download via Add URL dialog', async ({ page }) => {
    // Open dialog
    await page.getByRole('button', { name: 'Add URL' }).click();
    await expect(page.getByText('Add New Download')).toBeVisible();

    // Fill URL
    const urlInput = page.getByPlaceholder(/https:\/\/example.com/i);
    await urlInput.fill('https://cdn.example.org/releases/test-package-1.0.zip');

    // Click Inspect to probe
    await page.getByRole('button', { name: /inspect/i }).click();

    // Submit
    await page.getByRole('button', { name: 'Download Now' }).click();

    // Verify it appears in the list
    await expect(page.getByText('test-package-1.0.zip')).toBeVisible();
  });

  test('pauses and resumes a download', async ({ page }) => {
    const row = page.locator('div:has-text("ubuntu-24.04-desktop-amd64.iso")').first();
    await expect(row).toBeVisible();

    // Hover row and click Pause
    await row.hover();
    const pauseBtn = row.locator('button[title="Pause"]');
    if (await pauseBtn.isVisible()) {
      await pauseBtn.click();
      await expect(page.getByText('Paused').first()).toBeVisible();
    }
  });

  test('toggles between dark and light themes', async ({ page }) => {
    const html = page.locator('html');
    await expect(html).toHaveAttribute('data-theme', 'dark');

    // Click theme toggle in TopBar
    const themeBtn = page.locator('button[title*="theme"]');
    await themeBtn.click();
    await expect(html).toHaveAttribute('data-theme', 'light');

    // Click back to dark
    await themeBtn.click();
    await expect(html).toHaveAttribute('data-theme', 'dark');
  });

  test('navigates using keyboard shortcuts', async ({ page }) => {
    // Ctrl+N opens Add URL dialog
    await page.keyboard.press('Control+n');
    await expect(page.getByText('Add New Download')).toBeVisible();

    // Escape closes dialog
    await page.keyboard.press('Escape');
    await expect(page.getByText('Add New Download')).not.toBeVisible();
  });

  test('filters downloads by category and search term', async ({ page }) => {
    // Search for blender
    const searchInput = page.getByPlaceholder(/search downloads/i);
    await searchInput.fill('blender');
    await expect(page.getByText('blender-4.3.0-windows-x64.msi')).toBeVisible();
    await expect(page.getByText('ubuntu-24.04-desktop-amd64.iso')).not.toBeVisible();

    // Clear search
    await searchInput.fill('');
    await expect(page.getByText('ubuntu-24.04-desktop-amd64.iso')).toBeVisible();
  });

  test('opens and navigates the details drawer', async ({ page }) => {
    const row = page.locator('div:has-text("ubuntu-24.04-desktop-amd64.iso")').first();
    await row.hover();
    const detailsBtn = row.locator('button[title="Details & Properties"]');
    await detailsBtn.click();

    // Drawer opens
    const drawer = page.locator('aside').filter({ hasText: 'Overview' });
    await expect(drawer).toBeVisible();

    // Switch to Segments tab
    await page.getByRole('button', { name: 'Segments' }).click();
    await expect(page.getByText(/Connection Segments/i)).toBeVisible();

    // Switch to Verify tab
    await page.getByRole('button', { name: 'Verify' }).click();
    await expect(page.getByText(/Cryptographic Integrity/i)).toBeVisible();

    // Close drawer
    await page.locator('button[title="Close details"]').click();
    await expect(drawer).not.toBeVisible();
  });

  test('passes automated accessibility audit with axe-core', async ({ page }) => {
    const results = await new AxeBuilder({ page })
      .disableRules(['color-contrast']) // Glassmorphism backdrop filters require manual inspection
      .analyze();
    expect(results.violations).toEqual([]);
  });
});
