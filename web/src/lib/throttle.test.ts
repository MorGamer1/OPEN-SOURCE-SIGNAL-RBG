import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { throttle } from './throttle';

describe('throttle', () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it('sends the first call at once and collapses the rest of the window into the newest', () => {
    const fn = vi.fn();
    const t = throttle(fn, 100);
    t.call(1);
    t.call(2);
    t.call(3);
    expect(fn.mock.calls).toEqual([[1]]);
    vi.advanceTimersByTime(100);
    expect(fn.mock.calls).toEqual([[1], [3]]);
  });

  it('keeps the rate down while calls keep coming, and goes quiet when they stop', () => {
    const fn = vi.fn();
    const t = throttle(fn, 100);
    for (let ms = 0; ms < 1000; ms += 10) {
      t.call(ms);
      vi.advanceTimersByTime(10);
    }
    expect(fn.mock.calls.length).toBeGreaterThanOrEqual(9);
    expect(fn.mock.calls.length).toBeLessThanOrEqual(11);
    vi.advanceTimersByTime(1000);
    const settled = fn.mock.calls.length;
    vi.advanceTimersByTime(1000);
    expect(fn.mock.calls.length).toBe(settled);
    expect(fn.mock.calls.at(-1)).toEqual([990]); // the last value is never lost
  });

  it('starts a fresh window after a quiet period', () => {
    const fn = vi.fn();
    const t = throttle(fn, 100);
    t.call('a');
    vi.advanceTimersByTime(500);
    t.call('b');
    expect(fn.mock.calls).toEqual([['a'], ['b']]);
  });

  it('flush sends the pending call immediately, and only once', () => {
    const fn = vi.fn();
    const t = throttle(fn, 100);
    t.call(1);
    t.call(2);
    t.flush();
    expect(fn.mock.calls).toEqual([[1], [2]]);
    t.flush();
    vi.advanceTimersByTime(300);
    expect(fn.mock.calls).toEqual([[1], [2]]);
  });

  it('cancel drops the pending call', () => {
    const fn = vi.fn();
    const t = throttle(fn, 100);
    t.call(1);
    t.call(2);
    t.cancel();
    vi.advanceTimersByTime(300);
    expect(fn.mock.calls).toEqual([[1]]);
    t.call(3);
    expect(fn.mock.calls).toEqual([[1], [3]]);
  });
});
