import { useEffect, useRef } from 'react';
import { throttle, type Throttled } from '../lib/throttle';

/** A throttled function that keeps its identity across renders and always calls the newest `fn`. */
export function useThrottled<A extends unknown[]>(fn: (...args: A) => void, ms: number): Throttled<A> {
  const latest = useRef(fn);
  latest.current = fn;
  const throttled = useRef<Throttled<A> | null>(null);
  if (!throttled.current) throttled.current = throttle((...args: A) => latest.current(...args), ms);
  useEffect(() => {
    const t = throttled.current;
    return () => t?.flush();
  }, []);
  return throttled.current;
}
