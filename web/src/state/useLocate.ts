import { useCallback, useEffect, useRef, useState } from 'react';
import { api } from '../api/client';
import type { LocateRun } from '../api/types';
import { describeError } from './toasts';

/** The daemon lets go by itself after this long, so a closed browser tab cannot leave lights stuck. */
const SECONDS = 20;
/** While something is being shown, ask again this often so it stays lit. */
const REFRESH_MS = 8000;
/** Moving a slider sends one request when it settles, not one per step. */
const SETTLE_MS = 120;

/**
 * Lights a run of one device's LEDs (and turns the rest of that device off) while a setup tool is
 * showing it. `show` can be called as often as you like; `stop` hands the device back to the
 * effect. Unmounting lets go as well.
 */
export function useLocate(deviceId: string) {
  const wanted = useRef<LocateRun | null>(null);
  const settle = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const [lit, setLit] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const send = useCallback(async () => {
    const run = wanted.current;
    try {
      if (run) await api.locate(deviceId, { ...run, seconds: SECONDS });
      else await api.stopLocate(deviceId);
      setError(null);
    } catch (e) {
      setError(describeError(e));
    }
  }, [deviceId]);

  const show = useCallback(
    (run: LocateRun) => {
      wanted.current = run;
      setLit(true);
      clearTimeout(settle.current);
      settle.current = setTimeout(() => void send(), SETTLE_MS);
    },
    [send],
  );

  const stop = useCallback(() => {
    wanted.current = null;
    setLit(false);
    clearTimeout(settle.current);
    void send();
  }, [send]);

  useEffect(() => {
    if (!lit) return;
    const timer = setInterval(() => void send(), REFRESH_MS);
    return () => clearInterval(timer);
  }, [lit, send]);

  useEffect(
    () => () => {
      clearTimeout(settle.current);
      if (wanted.current) {
        wanted.current = null;
        api.stopLocate(deviceId).catch(() => undefined);
      }
    },
    [deviceId],
  );

  return { show, stop, lit, error };
}
