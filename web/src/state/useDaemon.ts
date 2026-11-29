import { useEffect, useState } from 'react';
import { api, socketUrl } from '../api/client';
import { decodePreview } from '../api/preview';
import { previewStore } from '../api/preview-store';
import type { DaemonState, EffectInfo } from '../api/types';

/** Where the live connection to the daemon stands. */
export type Link = 'connecting' | 'open' | 'closed';

const MIN_RETRY_MS = 500;
const MAX_RETRY_MS = 5000;

/**
 * Keeps one WebSocket to the daemon: full state as JSON whenever something changes, and preview
 * frames as binary. Reconnects by itself. While the tab is hidden the socket is closed, so the
 * daemon stops building previews for nobody.
 */
export function useDaemon(): { state: DaemonState | null; link: Link } {
  const [state, setState] = useState<DaemonState | null>(null);
  const [link, setLink] = useState<Link>('connecting');

  useEffect(() => {
    let socket: WebSocket | null = null;
    let retry: ReturnType<typeof setTimeout> | undefined;
    let attempt = 0;
    let disposed = false;

    const close = () => {
      if (retry !== undefined) clearTimeout(retry);
      retry = undefined;
      if (socket) {
        const s = socket;
        socket = null;
        s.onclose = null;
        s.onerror = null;
        s.onmessage = null;
        s.close();
      }
      previewStore.set(null);
    };

    const connect = () => {
      if (disposed || document.hidden || socket) return;
      setLink('connecting');
      const s = new WebSocket(socketUrl());
      s.binaryType = 'arraybuffer';
      socket = s;
      s.onopen = () => {
        attempt = 0;
        setLink('open');
      };
      s.onmessage = (event: MessageEvent<unknown>) => {
        if (typeof event.data === 'string') {
          try {
            setState(JSON.parse(event.data) as DaemonState);
          } catch {
            // Ignore a message that is not valid JSON; the next one replaces it anyway.
          }
        } else if (event.data instanceof ArrayBuffer) {
          const frame = decodePreview(event.data);
          if (frame) previewStore.set(frame);
        }
      };
      s.onclose = () => {
        socket = null;
        previewStore.set(null);
        if (disposed) return;
        setLink('closed');
        const delay = Math.min(MIN_RETRY_MS * 2 ** attempt, MAX_RETRY_MS);
        attempt += 1;
        retry = setTimeout(connect, delay);
      };
      s.onerror = () => s.close();
    };

    const onVisibility = () => {
      if (document.hidden) close();
      else connect();
    };

    // Paint something right away; the socket's first message replaces it.
    api.state().then(
      (s) => !disposed && setState((old) => old ?? s),
      () => undefined,
    );
    connect();
    document.addEventListener('visibilitychange', onVisibility);
    return () => {
      disposed = true;
      document.removeEventListener('visibilitychange', onVisibility);
      close();
    };
  }, []);

  return { state, link };
}

/** The effect catalogue. It only changes when the daemon is upgraded, so it is read once. */
export function useEffectCatalogue(): EffectInfo[] {
  const [effects, setEffects] = useState<EffectInfo[]>([]);
  useEffect(() => {
    let live = true;
    api.effects().then(
      (list) => live && setEffects(list),
      () => undefined,
    );
    return () => {
      live = false;
    };
  }, []);
  return effects;
}
