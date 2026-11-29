/**
 * Calls `fn` at most once every `ms`: the first call goes out at once, and calls that arrive
 * inside the window collapse into one trailing call with the newest arguments.
 */
export interface Throttled<A extends unknown[]> {
  call: (...args: A) => void;
  /** Sends the pending call now, if there is one. */
  flush: () => void;
  /** Drops the pending call. */
  cancel: () => void;
}

export function throttle<A extends unknown[]>(fn: (...args: A) => void, ms: number): Throttled<A> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  let pending: A | undefined;

  const open = () => {
    timer = setTimeout(() => {
      timer = undefined;
      if (pending) {
        const args = pending;
        pending = undefined;
        fn(...args);
        open(); // the trailing call starts a new window
      }
    }, ms);
  };

  return {
    call(...args) {
      if (timer === undefined) {
        fn(...args);
        open();
      } else {
        pending = args;
      }
    },
    flush() {
      if (pending) {
        const args = pending;
        pending = undefined;
        if (timer !== undefined) clearTimeout(timer);
        fn(...args);
        open();
      }
    },
    cancel() {
      pending = undefined;
      if (timer !== undefined) {
        clearTimeout(timer);
        timer = undefined;
      }
    },
  };
}
