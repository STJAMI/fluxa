import {
  CoreCommandMap,
  CoreEvent,
  InitialStateSnapshot,
} from './types.gen';

export type DispatchArgs<K extends keyof CoreCommandMap> =
  CoreCommandMap[K]['payload'] extends undefined | never
    ? [command: K]
    : [command: K, payload: CoreCommandMap[K]['payload']];

export interface CoreClient {
  readonly isMock?: boolean;
  dispatch<K extends keyof CoreCommandMap>(
    ...args: DispatchArgs<K>
  ): Promise<CoreCommandMap[K]['result']>;

  subscribe(handler: (event: CoreEvent) => void): () => void;
  revealInFolder(path: string, downloadId?: string): Promise<void>;
  openFile(path: string, downloadId?: string): Promise<void>;
  pickFolder?(initialDir?: string): Promise<string | null>;
  pickDirectory(): Promise<string | null>;
  getSnapshot?(): InitialStateSnapshot | undefined;
  simulateTick?(): void;
  stopProgressSimulation?(): void;
  waitUntilReady?(): Promise<void>;
  dispose?(): void;
}

export function isTauriEnvironment(): boolean {
  if (typeof window === 'undefined') return false;
  return '__TAURI_INTERNALS__' in window || '__TAURI__' in window;
}

// ---------------------------------------------------------------------------
// Real Tauri Core Client implementation
// ---------------------------------------------------------------------------
export class TauriCoreClient implements CoreClient {
  readonly isMock = false;
  private subscribers = new Set<(event: CoreEvent) => void>();
  private unlistenFn: (() => void) | null = null;
  public readonly readyPromise: Promise<void>;
  public static hasWarnedMismatch = false;

  constructor() {
    this.readyPromise = this.initEventListener();
  }

  async waitUntilReady(): Promise<void> {
    await this.readyPromise;
  }

  dispose(): void {
    if (this.unlistenFn) {
      this.unlistenFn();
      this.unlistenFn = null;
    }
    this.subscribers.clear();
  }

  private async initEventListener() {
    try {
      const { listen } = await import('@tauri-apps/api/event');
      const unlisten = await listen<unknown>('fluxa://core-event', (event) => {
        const raw = event.payload;
        // Runtime shape guard: wire payload must be an object with string "event" field
        if (
          typeof raw === 'object' &&
          raw !== null &&
          'event' in raw &&
          typeof (raw as { event: unknown }).event === 'string'
        ) {
          const coreEvent = raw as CoreEvent;
          for (const handler of this.subscribers) {
            handler(coreEvent);
          }
        } else {
          if (!TauriCoreClient.hasWarnedMismatch) {
            TauriCoreClient.hasWarnedMismatch = true;
            console.warn('[TauriCoreClient] Received unexpected wire event shape:', raw);
          }
        }
      });
      this.unlistenFn = unlisten;
    } catch (err) {
      console.warn('[TauriCoreClient] Failed to bind core event listener:', err);
    }
  }

  async dispatch<K extends keyof CoreCommandMap>(
    ...args: DispatchArgs<K>
  ): Promise<CoreCommandMap[K]['result']> {
    const { invoke } = await import('@tauri-apps/api/core');
    const command = args[0];
    const payload = args[1];
    const wireCommand = payload !== undefined ? { command, payload } : { command };
    return invoke('fluxa_dispatch', { command: wireCommand });
  }

  subscribe(handler: (event: CoreEvent) => void): () => void {
    this.subscribers.add(handler);
    return () => {
      this.subscribers.delete(handler);
    };
  }

  async revealInFolder(path: string, downloadId?: string): Promise<void> {
    try {
      await this.dispatch('open_folder', { path, download_id: downloadId });
    } catch (err) {
      console.error('[Tauri] revealInFolder failed:', err);
      const msg = err instanceof Error ? err.message : String(err);
      try {
        const { useFluxaStore } = await import('../store/useFluxaStore');
        useFluxaStore.getState().showErrorToast(msg, 'Open Folder Failed');
      } catch {}
      throw err;
    }
  }

  async openFile(path: string, downloadId?: string): Promise<void> {
    try {
      await this.dispatch('open_file', { path, download_id: downloadId });
    } catch (err) {
      console.error('[Tauri] openFile failed:', err);
      const msg = err instanceof Error ? err.message : String(err);
      try {
        const { useFluxaStore } = await import('../store/useFluxaStore');
        useFluxaStore.getState().showErrorToast(msg, 'Open File Failed');
      } catch {}
      throw err;
    }
  }

  async pickFolder(initialDir?: string): Promise<string | null> {
    try {
      const { invoke } = await import('@tauri-apps/api/core');
      const selected = await invoke<string | null>('pick_folder', {
        initialDir: initialDir?.trim() || null,
      });
      return typeof selected === 'string' && selected.trim() ? selected : null;
    } catch (err) {
      console.warn('[TauriCoreClient] pick_folder failed:', err);
      return null;
    }
  }

  async pickDirectory(): Promise<string | null> {
    return this.pickFolder();
  }
}

// ---------------------------------------------------------------------------
// Lazy proxy for MockCoreClient so mock code is never loaded in Tauri builds
// ---------------------------------------------------------------------------
class LazyMockCoreClientProxy implements CoreClient {
  readonly isMock = true;
  private real: CoreClient | null = null;
  private loadPromise: Promise<CoreClient>;
  private pendingSubscribers = new Map<(event: CoreEvent) => void, { unsub?: () => void; cancelled: boolean }>();

  constructor() {
    this.loadPromise = import('./mockCoreClient').then(({ MockCoreClient }) => {
      const client = new MockCoreClient();
      this.real = client;
      for (const [handler, entry] of this.pendingSubscribers.entries()) {
        if (!entry.cancelled) {
          entry.unsub = client.subscribe(handler);
        }
      }
      this.pendingSubscribers.clear();
      return client;
    });
  }

  async dispatch<K extends keyof CoreCommandMap>(
    ...args: DispatchArgs<K>
  ): Promise<CoreCommandMap[K]['result']> {
    const client = this.real ?? (await this.loadPromise);
    return (client.dispatch as (...a: DispatchArgs<K>) => Promise<CoreCommandMap[K]['result']>)(...args);
  }

  subscribe(handler: (event: CoreEvent) => void): () => void {
    if (this.real) {
      return this.real.subscribe(handler);
    }
    const entry: { unsub?: () => void; cancelled: boolean } = { cancelled: false };
    this.pendingSubscribers.set(handler, entry);
    return () => {
      entry.cancelled = true;
      if (entry.unsub) {
        entry.unsub();
      }
      this.pendingSubscribers.delete(handler);
    };
  }

  async revealInFolder(path: string, downloadId?: string): Promise<void> {
    const client = this.real ?? (await this.loadPromise);
    return client.revealInFolder(path, downloadId);
  }

  async openFile(path: string, downloadId?: string): Promise<void> {
    const client = this.real ?? (await this.loadPromise);
    return client.openFile(path, downloadId);
  }

  async pickFolder(initialDir?: string): Promise<string | null> {
    const client = this.real ?? (await this.loadPromise);
    return client.pickFolder ? client.pickFolder(initialDir) : client.pickDirectory();
  }

  async pickDirectory(): Promise<string | null> {
    return this.pickFolder();
  }

  getSnapshot(): InitialStateSnapshot | undefined {
    return this.real?.getSnapshot?.();
  }

  simulateTick(): void {
    this.real?.simulateTick?.();
  }

  stopProgressSimulation(): void {
    this.real?.stopProgressSimulation?.();
  }

  async waitUntilReady(): Promise<void> {
    await this.loadPromise;
  }
}

// ---------------------------------------------------------------------------
// Singleton core client accessor
// ---------------------------------------------------------------------------
let instance: CoreClient | null = null;

export function setCoreClient(client: CoreClient | null): void {
  instance = client;
}

export function getCoreClient(): CoreClient {
  if (!instance) {
    if (isTauriEnvironment()) {
      instance = new TauriCoreClient();
    } else {
      instance = new LazyMockCoreClientProxy();
    }
  }
  return instance;
}

export const coreClient: CoreClient & {
  pickFolder(initialDir?: string): Promise<string | null>;
} = {
  get isMock() {
    return getCoreClient().isMock;
  },
  dispatch(...args: any[]) {
    return (getCoreClient().dispatch as any)(...args);
  },
  subscribe(handler) {
    return getCoreClient().subscribe(handler);
  },
  async revealInFolder(path: string, downloadId?: string): Promise<void> {
    try {
      await this.dispatch('open_folder', { path, download_id: downloadId });
    } catch (err) {
      console.error('[Tauri] revealInFolder failed:', err);
      const msg = err instanceof Error ? err.message : String(err);
      try {
        const { useFluxaStore } = await import('../store/useFluxaStore');
        useFluxaStore.getState().showErrorToast(msg, 'Open Folder Failed');
      } catch {}
      throw err;
    }
  },
  async openFile(path: string, downloadId?: string): Promise<void> {
    try {
      await this.dispatch('open_file', { path, download_id: downloadId });
    } catch (err) {
      console.error('[Tauri] openFile failed:', err);
      const msg = err instanceof Error ? err.message : String(err);
      try {
        const { useFluxaStore } = await import('../store/useFluxaStore');
        useFluxaStore.getState().showErrorToast(msg, 'Open File Failed');
      } catch {}
      throw err;
    }
  },
  pickFolder(initialDir?: string) {
    const client = getCoreClient();
    return client.pickFolder ? client.pickFolder(initialDir) : client.pickDirectory();
  },
  pickDirectory() {
    return getCoreClient().pickDirectory();
  },
  getSnapshot() {
    return getCoreClient().getSnapshot?.();
  },
  simulateTick() {
    return getCoreClient().simulateTick?.();
  },
  stopProgressSimulation() {
    return getCoreClient().stopProgressSimulation?.();
  },
  async waitUntilReady() {
    return getCoreClient().waitUntilReady?.();
  },
};
