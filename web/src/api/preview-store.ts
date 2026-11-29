import { useEffect, useState } from 'react';
import type { PreviewFrame } from './preview';

type Listener = () => void;

/**
 * Holds the newest preview frame outside React. Frames arrive up to 20 times a second and are
 * drawn straight onto canvases, so they must not go through React state.
 */
class PreviewStore {
  private frame: PreviewFrame | null = null;
  private listeners = new Set<Listener>();

  get(): PreviewFrame | null {
    return this.frame;
  }

  set(frame: PreviewFrame | null): void {
    this.frame = frame;
    for (const listener of [...this.listeners]) listener();
  }

  subscribe(listener: Listener): () => void {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }
}

export const previewStore = new PreviewStore();

export interface PreviewStats {
  fps: number;
  frameMicros: number;
}

/** Engine speed for display. Refreshed twice a second so the numbers stay readable. */
export function usePreviewStats(): PreviewStats | null {
  const [stats, setStats] = useState<PreviewStats | null>(null);
  useEffect(() => {
    const read = () => {
      const f = previewStore.get();
      setStats((old) => {
        if (!f) return old === null ? old : null;
        if (old && old.fps === f.fps && old.frameMicros === f.frameMicros) return old;
        return { fps: f.fps, frameMicros: f.frameMicros };
      });
    };
    read();
    const timer = setInterval(read, 500);
    return () => clearInterval(timer);
  }, []);
  return stats;
}
