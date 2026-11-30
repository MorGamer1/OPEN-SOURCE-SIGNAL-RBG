import { useEffect, useRef, useState } from 'react';
import { api } from '../api/client';
import type { ControllerRef, PartConfig } from '../api/types';
import { useLocate } from '../state/useLocate';
import { describeError } from '../state/toasts';

const SAVE_AFTER_MS = 350;

/**
 * Sets how each ring hangs. A ring's LEDs are a chain: one of them is first, and the chain runs
 * round one way. The picture on screen only matches the real fan when OpenLumen knows which LED is
 * at the top and which way the chain goes.
 */
export function RingTools({ controller, parts }: { controller: ControllerRef; parts: PartConfig[] }) {
  const locate = useLocate(controller.id);
  const [shown, setShown] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const latest = useRef(parts);
  latest.current = parts;
  const rings = parts.filter((p) => p.shape === 'ring' && p.count >= 3);
  if (rings.length === 0) return null;

  const save = async (name: string, change: Partial<Pick<PartConfig, 'top' | 'reverse'>>) => {
    const next = latest.current.map((p) => {
      if (p.name !== name) return p;
      const merged: PartConfig = { ...p, ...change };
      if (!merged.top) delete merged.top;
      if (!merged.reverse) delete merged.reverse;
      return merged;
    });
    try {
      await api.putSplits(controller.id, next);
      setError(null);
    } catch (e) {
      setError(describeError(e));
    }
  };

  return (
    <section aria-label="How the rings hang" className="grid gap-3 border-t border-hairline pt-4">
      <h3 className="font-medium">Rings: top and direction</h3>
      <p className="text-meta text-muted">
        A ring's LEDs run in a chain, and the chain starts somewhere. To make the picture match the real fan, look at it from the front. Press Show direction: the first LED
        lights red, the second green, the third blue. If red, green, blue goes the way a clock's hands go, choose clockwise; if not, counter-clockwise. Then step the top LED
        until the single LED that lights is at 12 o'clock.
      </p>
      {rings.map((p) => (
        <RingRow
          key={p.name}
          part={p}
          shown={shown === p.name}
          onShowDirection={() => {
            setShown(p.name);
            locate.show({ first: p.first, count: p.count, mode: 'direction' });
          }}
          onShowTop={(top) => {
            setShown(p.name);
            locate.show({ first: p.first + top, count: 1 });
          }}
          onStop={() => {
            setShown(null);
            locate.stop();
          }}
          onChange={(change) => save(p.name, change)}
        />
      ))}
      {(error ?? locate.error) && (
        <p role="alert" className="border-l-2 border-fault pl-3 text-fault">
          {error ?? locate.error}
        </p>
      )}
    </section>
  );
}

function RingRow({
  part,
  shown,
  onShowDirection,
  onShowTop,
  onStop,
  onChange,
}: {
  part: PartConfig;
  shown: boolean;
  onShowDirection: () => void;
  onShowTop: (top: number) => void;
  onStop: () => void;
  onChange: (change: Partial<Pick<PartConfig, 'top' | 'reverse'>>) => void;
}) {
  const saved = part.top ?? 0;
  const savedReverse = !!part.reverse;
  const [top, setTop] = useState(saved);
  const [reverse, setReverse] = useState(savedReverse);
  const [seen, setSeen] = useState(`${saved}/${savedReverse}`);
  // Show what the daemon says once it says something new. Until then, what was just chosen stays.
  if (`${saved}/${savedReverse}` !== seen) {
    setSeen(`${saved}/${savedReverse}`);
    setTop(saved);
    setReverse(savedReverse);
  }
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  useEffect(() => () => clearTimeout(timer.current), []);

  const moveTo = (next: number) => {
    const wrapped = ((next % part.count) + part.count) % part.count;
    setTop(wrapped);
    onShowTop(wrapped);
    clearTimeout(timer.current);
    timer.current = setTimeout(() => onChange({ top: wrapped }), SAVE_AFTER_MS);
  };

  return (
    <div className="grid gap-2 border border-hairline p-3">
      <div className="font-medium">
        {part.name} <span className="text-muted">({part.count} LEDs)</span>
      </div>
      <div className="flex flex-wrap items-center gap-2">
        <button type="button" className="btn" onClick={onShowDirection}>
          Show direction
        </button>
        {shown && (
          <button type="button" className="btn btn-quiet" onClick={onStop}>
            Stop
          </button>
        )}
      </div>
      <div className="flex flex-wrap items-center gap-2">
        <span className="text-muted">Top LED</span>
        <button type="button" className="btn" aria-label={`${part.name}: previous top LED`} onClick={() => moveTo(top - 1)}>
          {'−'}
        </button>
        <input
          type="number"
          className="field"
          style={{ width: '5rem' }}
          aria-label={`${part.name}: which LED is at the top, 1 to ${part.count}`}
          min={1}
          max={part.count}
          value={top + 1}
          onChange={(e) => {
            const n = Number(e.currentTarget.value);
            if (Number.isInteger(n) && n >= 1 && n <= part.count) moveTo(n - 1);
          }}
        />
        <button type="button" className="btn" aria-label={`${part.name}: next top LED`} onClick={() => moveTo(top + 1)}>
          +
        </button>
        <span className="text-meta text-muted">of {part.count}</span>
      </div>
      <fieldset className="flex flex-wrap items-center gap-4">
        <legend className="sr-only">{part.name}: which way the chain runs</legend>
        <label className="flex items-center gap-2">
          <input
            type="radio"
            name={`dir-${part.name}`}
            checked={!reverse}
            onChange={() => {
              setReverse(false);
              onChange({ reverse: false });
            }}
          />
          Clockwise
        </label>
        <label className="flex items-center gap-2">
          <input
            type="radio"
            name={`dir-${part.name}`}
            checked={reverse}
            onChange={() => {
              setReverse(true);
              onChange({ reverse: true });
            }}
          />
          Counter-clockwise
        </label>
      </fieldset>
    </div>
  );
}
