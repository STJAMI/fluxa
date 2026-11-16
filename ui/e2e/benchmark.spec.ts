import { test, expect } from '@playwright/test';

test.describe('Fluxa Virtualized Scroll Benchmark', () => {
  test.beforeEach(async ({ page }) => {
    await page.goto('/');
    await expect(page.locator('header')).toBeVisible();
  });

  test('scrolls 1,000 virtualized downloads (20 active with 4-segment canvases and live 5 Hz diffs) with p95 frame time <= 20ms', async ({ page }) => {
    page.on('console', (msg) => console.log(msg.text()));
    await page.waitForFunction(() => (window as any).__fluxaStore?.getState()?.initialized === true);

    // Populate store with 1,000 items:
    // First 20 items are downloading with 4-segment canvases each
    await page.evaluate(() => {
      const store = (window as any).__fluxaStore;
      if (!store) throw new Error('Store not available on window');

      const downloads: Record<string, any> = {};
      const downloadIds: string[] = [];

      for (let i = 0; i < 1000; i++) {
        const id = `dl-perf-${i}`;
        downloadIds.push(id);
        const isDownloading = i < 20;
        const totalSize = 150_000_000;
        const downloaded = isDownloading ? 30_000_000 : 150_000_000;

        const segments = isDownloading
          ? [
              { idx: 0, start: 0, end: 37_499_999, downloaded: 7_500_000, active: true, speed_bps: 2_000_000 },
              { idx: 1, start: 37_500_000, end: 74_999_999, downloaded: 7_500_000, active: true, speed_bps: 2_000_000 },
              { idx: 2, start: 75_000_000, end: 112_499_999, downloaded: 7_500_000, active: true, speed_bps: 2_000_000 },
              { idx: 3, start: 112_500_000, end: 149_999_999, downloaded: 7_500_000, active: true, speed_bps: 2_000_000 },
            ]
          : [];

        downloads[id] = {
          id,
          url: `https://dist.example.org/packages/file-${i}.zip`,
          final_url: `https://dist.example.org/packages/file-${i}.zip`,
          mirrors: [],
          file_name: `file-${i.toString().padStart(4, '0')}.zip`,
          dir: 'C:\\Users\\Bench\\Downloads',
          size: totalSize,
          downloaded,
          status: isDownloading ? 'downloading' : 'completed',
          kind: 'https',
          mode: 'segmented',
          category_id: 'cat-compressed',
          queue_id: null,
          max_connections: 4,
          speed_limit_bps: null,
          speed_bps: isDownloading ? 8_000_000 : 0,
          error: null,
          created_at: Date.now() - i * 5000,
          headers: {},
          segments,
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
        sidebarCounts: {
          all: 1000,
          downloading: 20,
          queued: 0,
          completed: 980,
          failed: 0,
          categoryCounts: { 'cat-compressed': 1000 },
        },
      });

      // Synchronize mock core client snapshot for simulateTick
      const client = (window as any).__fluxaCoreClient;
      if (client && client.getSnapshot) {
        const snap = client.getSnapshot();
        if (snap) {
          snap.downloads = Object.values(downloads);
        }
      }
    });

    // Deterministic settled signal (replaces 600ms sleep):
    // 1. Initial item in viewport is mounted and visible
    await expect(page.locator('[data-testid="download-row-dl-perf-0"]')).toBeVisible();

    // 2. Canvases are rendered and laid out with positive dimensions
    await page.waitForFunction(() => {
      const canvases = document.querySelectorAll('canvas');
      return canvases.length > 0 && Array.from(canvases).some((c) => c.clientWidth > 0 && c.clientHeight > 0);
    });

    // 3. Virtual container has computed full scrollHeight for 1,000 items (> 50,000 px)
    await page.waitForFunction(() => {
      const container = (document.querySelector('[data-testid="virtual-download-list"]') ||
        document.querySelector('main .overflow-y-auto')) as HTMLElement | null;
      return container !== null && container.scrollHeight > 50_000;
    });

    // 4. Double rAF paint flush
    await page.evaluate(
      () => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)))
    );

    // Drive scrolling from inside rAF loop with live 5 Hz diffs during the 3 s scroll
    const metrics = await page.evaluate(() => new Promise<{
      avgMs: number; p95Ms: number; fps: number; samples: number; droppedFrames: number;
    }>((resolve) => {
      const container = (document.querySelector('[data-testid="virtual-download-list"]') ||
        document.querySelector('main .overflow-y-auto')) as HTMLElement;
      if (!container) throw new Error('Virtualized scroll container not found');

      // Live 5 Hz diffs (every 200 ms) via production coreClient event loop
      const diffInterval = setInterval(() => {
        const client = (window as any).__fluxaCoreClient;
        if (client && client.simulateTick) {
          client.simulateTick();
        }
      }, 200);

      const frameDeltas: number[] = [];
      const durationMs = 3000;
      const maxScroll = Math.max(1000, container.scrollHeight - container.clientHeight);
      let pos = 0;
      let lastTime = 0;
      let startTime = 0;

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

        if (now - startTime < durationMs) {
          pos = (pos + 80) % maxScroll;
          container.scrollTop = pos;
          requestAnimationFrame(frame);
        } else {
          clearInterval(diffInterval);

          // Discard warmup frames (first 5)
          const samples = frameDeltas.slice(5).sort((a, b) => a - b);
          const sum = samples.reduce((acc, t) => acc + t, 0);
          const avg = samples.length > 0 ? sum / samples.length : 16.6;
          const p50 = samples[Math.floor(samples.length * 0.50)];
          const p75 = samples[Math.floor(samples.length * 0.75)];
          const p85 = samples[Math.floor(samples.length * 0.85)];
          const p90 = samples[Math.floor(samples.length * 0.90)];
          const p95 = samples[Math.floor(samples.length * 0.95)];
          const max = samples[samples.length - 1];

          console.log(`[Percentile distribution] p50: ${p50}ms | p75: ${p75}ms | p85: ${p85}ms | p90: ${p90}ms | p95: ${p95}ms | max: ${max}ms`);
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
      `[Realistic Benchmark (Overscan 5, 20 Downloading + 4-Seg Canvases + 5 Hz Diffs)] Avg: ${metrics.avgMs} ms | p95: ${metrics.p95Ms} ms | FPS: ${metrics.fps} | Dropped (>20ms): ${metrics.droppedFrames}/${metrics.samples}`
    );

    // Threshold stays 20ms
    expect(metrics.p95Ms).toBeLessThanOrEqual(20);
  });
});
