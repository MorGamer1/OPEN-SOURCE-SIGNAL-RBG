import { useCallback, useEffect, useRef, useState } from 'react';

/**
 * A control shows what its user just did instead of waiting for the daemon to confirm it.
 * `server` is the daemon's value; after the last change `holdMs` pass and the control follows
 * the daemon again (which by then has either applied the change or corrected it).
 */
export function useHeldValue<T>(server: T, holdMs = 800): [T, (value: T) => void] {
  const [held, setHeld] = useState<{ value: T } | null>(null);
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);

  const set = useCallback(
    (value: T) => {
      setHeld({ value });
      clearTimeout(timer.current);
      timer.current = setTimeout(() => setHeld(null), holdMs);
    },
    [holdMs],
  );

  useEffect(() => () => clearTimeout(timer.current), []);
  return [held ? held.value : server, set];
}
