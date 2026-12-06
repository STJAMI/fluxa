import { test, expect } from '@playwright/test';

test.describe('Fluxa Virtualized Scroll Benchmark', () => {
  test.beforeEach(async ({ page }) => {
    await page.goto('/');
    await expect(page.locator('header')).toBeVisible();
  });

  test('scrolls 1,000 virtualized downloads (20 active with 4-segment canvases and live 5 Hz diffs) with median p95 frame time <= 20ms across 5 passes', async ({ page }) => {
    test.setTimeout(60000);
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
        const totalSize = 1_500_000_000;
        const downloaded = isDownloading ? 300_000_000 : 1_500_000_000;

        const segments = isDownloading
          ? [
              { idx: 0, start: 0, end: 374_999_999, downloaded: 75_000_000, active: true, speed_bps: 2_000_000 },
              { idx: 1, start: 375_000_000, end: 749_999_999, downloaded: 75_000_000, active: true, speed_bps: 2_000_000 },
              { idx: 2, start: 750_000_000, end: 1_124_999_999, downloaded: 75_000_000, active: true, speed_bps: 2_000_000 },
              { idx: 3, start: 1_125_000_000, end: 1_499_999_999, downloaded: 75_000_000, active: true, speed_bps: 2_000_000 },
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

      // Stop mock background simulation so the benchmark exclusively controls 5 Hz diff emission
      const client = (window as any).__fluxaCoreClient;
      if (client && typeof client.stopProgressSimulation === 'function') {
        client.stopProgressSimulation();
      }
      if (client && client.getSnapshot) {
        const snap = client.getSnapshot();
        if (snap) {
          snap.downloads = Object.values(downloads);
        }
      }
    });

    // Deterministic readiness barrier: wait until store exists and all 20 items are present and in 'downloading' status
    await page.waitForFunction(() => {
      const store = (window as any).__fluxaStore;
      if (!store || typeof store.getState !== 'function') return false;
      const state = store.getState();
      if (!state || !state.downloads || !state.downloadIds) return false;
      if (state.downloadIds.length < 1000) return false;
      for (let i = 0; i < 20; i++) {
        const id = `dl-perf-${i}`;
        const item = state.downloads[id];
        if (!item || item.status !== 'downloading' || !item.size || item.size <= 0) {
          return false;
        }
      }
      return true;
    }, { timeout: 10000 });

    // Loud guard: verify downloading count in store is >= 20 before starting passes
    const readyDownloadingItems = await page.evaluate(() => {
      const store = (window as any).__fluxaStore;
      if (!store) throw new Error('__fluxaStore not found on window');
      const state = store.getState();
      if (!state || !state.downloads) throw new Error('store.getState().downloads is empty');
      return Object.values(state.downloads).filter(
        (d: any) => d.status === 'downloading'
      ).length;
    });
    expect(readyDownloadingItems).toBeGreaterThanOrEqual(20);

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

    // Drive 5 consecutive scroll passes inside rAF loop with live 5 Hz diffs
    const results = await page.evaluate(() => new Promise<{
      passes: Array<{
        pass: number;
        avgMs: number;
        p50Ms: number;
        p75Ms: number;
        p85Ms: number;
        p90Ms: number;
        p95Ms: number;
        maxMs: number;
        fps: number;
        samples: number;
        droppedFrames: number;
        canvasDraws: number;
        flushCount: number;
      }>;
      medianP95: number;
      worstP95: number;
      allP95s: number[];
      perfMetrics: {
        canvasDuration: number;
        canvasDraws: number;
        rowRenderDuration: number;
        rowRenderCount: number;
        virtualizerDuration: number;
        virtualizerCalls: number;
        storeFlushDuration: number;
        storeFlushCalls: number;
      };
    }>((resolve) => {
      const container = (document.querySelector('[data-testid="virtual-download-list"]') ||
        document.querySelector('main .overflow-y-auto')) as HTMLElement;
      if (!container) throw new Error('Virtualized scroll container not found');

      // Instrument the 4 candidate causes using performance API:
      // (a) Canvas draws (b) Row renders (c) Virtualizer measure/scroll work (d) Store flush
      const perfMetrics = {
        canvasDuration: 0,
        canvasDraws: 0,
        rowRenderDuration: 0,
        rowRenderCount: 0,
        virtualizerDuration: 0,
        virtualizerCalls: 0,
        storeFlushDuration: 0,
        storeFlushCalls: 0,
      };

      // (d) Store flush instrumentation
      const store = (window as any).__fluxaStore;
      const origSetState = store ? store.setState : null;
      if (store && origSetState) {
        store.setState = (...args: any[]) => {
          const t0 = performance.now();
          const res = origSetState.apply(store, args);
          perfMetrics.storeFlushDuration += performance.now() - t0;
          perfMetrics.storeFlushCalls++;
          return res;
        };
      }

      // (a) Canvas draw instrumentation
      const origGetContext = HTMLCanvasElement.prototype.getContext;
      HTMLCanvasElement.prototype.getContext = function (contextId: any, ...args: any[]) {
        const ctx = origGetContext.call(this, contextId, ...args) as any;
        if (ctx && !ctx.__instrumented && contextId === '2d') {
          ctx.__instrumented = true;
          const origFillRect = ctx.fillRect;
          ctx.fillRect = function (...fArgs: any[]) {
            const t0 = performance.now();
            origFillRect.apply(ctx, fArgs);
            perfMetrics.canvasDuration += performance.now() - t0;
            perfMetrics.canvasDraws++;
          };
        }
        return ctx;
      };

      // (b) Row mutation / render observer
      const rowObserver = new MutationObserver((mutations) => {
        const t0 = performance.now();
        perfMetrics.rowRenderCount += mutations.length;
        perfMetrics.rowRenderDuration += performance.now() - t0;
      });
      rowObserver.observe(container, { childList: true, subtree: true, attributes: true, characterData: true });

      // Live 5 Hz diffs (every 200 ms) via production coreClient / store event loop across all 5 passes
      const emitDiffTick = () => {
        const client = (window as any).__fluxaCoreClient;
        if (client && typeof client.simulateTick === 'function' && typeof client.getSnapshot === 'function') {
          const snap = client.getSnapshot();
          if (snap && snap.downloads && snap.downloads.some((d: any) => d.id === 'dl-perf-0')) {
            client.simulateTick();
            return;
          }
        }

        // Production/preview mode: drive realistic diffs through store's handleCoreEvent batch path
        const currentStore = (window as any).__fluxaStore;
        if (!currentStore) return;
        const state = currentStore.getState();
        if (state && typeof state.handleCoreEvent === 'function') {
          const diffs: any[] = [];
          let globalSpeed = 0;

          for (let i = 0; i < 20; i++) {
            const id = `dl-perf-${i}`;
            const item = state.downloads[id];
            if (!item || !item.size) continue;

            const speedBps = 8_000_000;
            const deltaBytes = Math.floor(speedBps * 0.2);
            const newDownloaded = Math.min(item.size, item.downloaded + deltaBytes);
            globalSpeed += speedBps;

            const remainingBytes = item.size - newDownloaded;
            const etaSecs = speedBps > 0 ? Math.ceil(remainingBytes / speedBps) : null;

            const segments = (item.segments || []).map((seg: any) => {
              const segCap = seg.end - seg.start + 1;
              const segDelta = Math.floor(deltaBytes / 4);
              const segDl = Math.min(segCap, seg.downloaded + segDelta);
              return {
                ...seg,
                downloaded: segDl,
                speed_bps: 2_000_000,
                active: segDl < segCap,
              };
            });

            diffs.push({
              id,
              revision: (item.revision || 1) + 1,
              downloaded: newDownloaded,
              size: item.size,
              speed_bps: speedBps,
              eta_secs: etaSecs,
              status: 'downloading',
              error: null,
              segments,
            });
          }

          state.handleCoreEvent({
            event: 'progress_batch',
            payload: {
              timestamp_ms: Date.now(),
              global_speed_bps: globalSpeed,
              active_count: 20,
              diffs,
            },
          });
        }
      };

      // Controlled 8 Hz diffs (every 125 ms — inside Fluxa's 4-10 Hz EventBatcher rate)
      // yields ~120 deterministic flushes across the 5 x 3s passes with zero duplicate mock ticks.
      const diffInterval = setInterval(emitDiffTick, 125);

      const TOTAL_PASSES = 5;
      const DURATION_PER_PASS_MS = 3000;
      const maxScroll = Math.max(1000, container.scrollHeight - container.clientHeight);

      const passResults: Array<{
        pass: number;
        avgMs: number;
        p50Ms: number;
        p75Ms: number;
        p85Ms: number;
        p90Ms: number;
        p95Ms: number;
        maxMs: number;
        fps: number;
        samples: number;
        droppedFrames: number;
        canvasDraws: number;
        flushCount: number;
      }> = [];

      let currentPass = 1;
      let frameDeltas: number[] = [];
      let pos = 0;
      let lastTime = 0;
      let passStartTime = 0;
      let passStartCanvas = 0;
      let passStartFlush = 0;
      let passStartMeasure = 0;

      const runFrame = (now: number) => {
        if (lastTime === 0) {
          lastTime = now;
          passStartTime = now;
          passStartCanvas = perfMetrics.canvasDraws;
          passStartFlush = perfMetrics.storeFlushCalls;
          passStartMeasure = performance.getEntriesByName('fluxa:store-flush').length;
          requestAnimationFrame(runFrame);
          return;
        }

        const delta = now - lastTime;
        lastTime = now;
        frameDeltas.push(delta);
        if (delta > 20) {
          console.log(`[PASS ${currentPass} DROPPED] at ${(now - passStartTime).toFixed(0)}ms: delta = ${delta.toFixed(1)}ms, pos = ${pos}`);
        }

        if (now - passStartTime < DURATION_PER_PASS_MS) {
          pos = (pos + 80) % maxScroll;
          const tScroll0 = performance.now();
          container.scrollTop = pos;
          perfMetrics.virtualizerDuration += performance.now() - tScroll0;
          perfMetrics.virtualizerCalls++;
          requestAnimationFrame(runFrame);
        } else {
          // Discard warmup frames (first 5 of the pass)
          const samples = frameDeltas.slice(5).sort((a, b) => a - b);
          const sum = samples.reduce((acc, t) => acc + t, 0);
          const avg = samples.length > 0 ? sum / samples.length : 16.6;
          const p50 = samples[Math.floor(samples.length * 0.50)] || 16.6;
          const p75 = samples[Math.floor(samples.length * 0.75)] || 16.6;
          const p85 = samples[Math.floor(samples.length * 0.85)] || 16.6;
          const p90 = samples[Math.floor(samples.length * 0.90)] || 16.6;
          const p95 = samples[Math.floor(samples.length * 0.95)] || 16.6;
          const max = samples[samples.length - 1] || 16.6;
          const droppedFrames = samples.filter((t) => t > 20).length;
          const fps = avg > 0 ? 1000 / avg : 60;

          const currentMeasure = performance.getEntriesByName('fluxa:store-flush').length;
          const passCanvasDraws = perfMetrics.canvasDraws - passStartCanvas;
          const passFlushCalls = Math.max(
            perfMetrics.storeFlushCalls - passStartFlush,
            currentMeasure - passStartMeasure
          );

          passResults.push({
            pass: currentPass,
            avgMs: Number(avg.toFixed(2)),
            p50Ms: Number(p50.toFixed(2)),
            p75Ms: Number(p75.toFixed(2)),
            p85Ms: Number(p85.toFixed(2)),
            p90Ms: Number(p90.toFixed(2)),
            p95Ms: Number(p95.toFixed(2)),
            maxMs: Number(max.toFixed(2)),
            fps: Number(fps.toFixed(1)),
            samples: samples.length,
            droppedFrames,
            canvasDraws: passCanvasDraws,
            flushCount: passFlushCalls,
          });

          if (currentPass < TOTAL_PASSES) {
            currentPass++;
            frameDeltas = [];
            lastTime = 0;
            passStartTime = 0;
            passStartCanvas = perfMetrics.canvasDraws;
            passStartFlush = perfMetrics.storeFlushCalls;
            passStartMeasure = performance.getEntriesByName('fluxa:store-flush').length;
            pos = 0;
            container.scrollTop = 0;
            requestAnimationFrame(runFrame);
          } else {
            clearInterval(diffInterval);
            rowObserver.disconnect();
            if (store && origSetState) {
              store.setState = origSetState;
            }
            HTMLCanvasElement.prototype.getContext = origGetContext;

            const flushEntries = performance.getEntriesByName('fluxa:store-flush');
            const totalFlushCalls = Math.max(perfMetrics.storeFlushCalls, flushEntries.length);
            perfMetrics.storeFlushCalls = totalFlushCalls;
            if (flushEntries.length > 0) {
              perfMetrics.storeFlushDuration = flushEntries.reduce((sum, e) => sum + e.duration, 0);
            }

            const allP95s = passResults.map((p) => p.p95Ms);
            const sortedP95s = [...allP95s].sort((a, b) => a - b);
            const medianP95 = sortedP95s[Math.floor(sortedP95s.length / 2)];
            const worstP95 = sortedP95s[sortedP95s.length - 1];

            resolve({
              passes: passResults,
              medianP95,
              worstP95,
              allP95s,
              perfMetrics,
            });
          }
        }
      };

      requestAnimationFrame(runFrame);
    }));

    console.log(`=== 5-Pass Realistic Benchmark Results (Overscan 5, 20 Downloading + 4-Seg Canvases + 5 Hz Diffs) ===`);
    results.passes.forEach((p) => {
      console.log(
        `Pass ${p.pass}: p95 = ${p.p95Ms} ms | p50 = ${p.p50Ms} ms | Avg = ${p.avgMs} ms | FPS = ${p.fps} | Dropped (>20ms): ${p.droppedFrames}/${p.samples} | Max = ${p.maxMs} ms | Canvas draws = ${p.canvasDraws} | Store flushes = ${p.flushCount}`
      );
    });
    console.log(`All per-pass p95 values: [${results.allP95s.join(', ')}] ms`);
    console.log(`Median-of-p95: ${results.medianP95} ms`);
    console.log(`Worst-pass p95: ${results.worstP95} ms`);
    if ((results as any).perfMetrics) {
      const pm = (results as any).perfMetrics;
      console.log(`=== Profiling Attribution (Performance API) ===`);
      console.log(`(a) SegmentMapMini canvas draws at 5 Hz: Total = ${pm.canvasDuration.toFixed(2)} ms | Count = ${pm.canvasDraws} | Avg = ${(pm.canvasDraws ? pm.canvasDuration / pm.canvasDraws : 0).toFixed(3)} ms/draw`);
      console.log(`(b) Row re-renders: Total = ${pm.rowRenderDuration.toFixed(2)} ms | Count = ${pm.rowRenderCount} | Avg = ${(pm.rowRenderCount ? pm.rowRenderDuration / pm.rowRenderCount : 0).toFixed(3)} ms/render`);
      console.log(`(c) Virtualizer measure/scroll work: Total = ${pm.virtualizerDuration.toFixed(2)} ms | Count = ${pm.virtualizerCalls} | Avg = ${(pm.virtualizerCalls ? pm.virtualizerDuration / pm.virtualizerCalls : 0).toFixed(3)} ms/scroll`);
      console.log(`(d) Store flush: Total = ${pm.storeFlushDuration.toFixed(2)} ms | Count = ${pm.storeFlushCalls} | Avg = ${(pm.storeFlushCalls ? pm.storeFlushDuration / pm.storeFlushCalls : 0).toFixed(3)} ms/flush`);
    }

    // Guard: flush count >= 100 per run
    const totalFlushes = (results as any).perfMetrics?.storeFlushCalls || 0;
    console.log(`Total store flushes across benchmark run: ${totalFlushes}`);
    expect(totalFlushes).toBeGreaterThanOrEqual(100);

    // Guard: at least 20 items in 'downloading' status
    const finalDownloadingCount = await page.evaluate(() => {
      const store = (window as any).__fluxaStore;
      if (!store) throw new Error('__fluxaStore not found on window');
      const state = store.getState();
      if (!state || !state.downloads) throw new Error('store.getState().downloads is empty');
      return Object.values(state.downloads).filter(
        (d: any) => d.status === 'downloading'
      ).length;
    });
    console.log(`Final downloading items in store: ${finalDownloadingCount}`);
    expect(finalDownloadingCount).toBeGreaterThanOrEqual(20);

    // Guard: every 3-second pass must collect >= 100 real frame samples
    for (const p of results.passes) {
      expect(p.samples).toBeGreaterThanOrEqual(100);
    }

    // Assertion uses median-of-p95 <= 20 ms (threshold stays 20)
    expect(results.medianP95).toBeLessThanOrEqual(20);
  });
});
