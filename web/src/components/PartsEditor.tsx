import { useState } from 'react';
import { api } from '../api/client';
import type { ControllerRef, PartConfig } from '../api/types';
import { plural } from '../lib/format';
import { appendPart, formatParts, nextFreeLed, parseParts } from '../lib/parts';
import { describeError } from '../state/toasts';
import { ChainMapper } from './ChainMapper';
import { RingTools } from './RingTools';
import { Field } from './ui';

const EXAMPLE = 'Fan 1, 1, 16, ring\nFan 2, 17, 32, ring\nStrip, 33, 62, strip';

/**
 * Splits a device into parts. A lighting header drives a whole chain (fans, a cooler, a strip) as
 * one long list of LEDs; here each physical thing gets its own run of LEDs, and then its own place
 * on the plot. One part per line, in a small text format that `lib/parts.ts` reads.
 */
export function PartsEditor({ controller, parts }: { controller: ControllerRef; parts: PartConfig[] | undefined }) {
  const saved = formatParts(parts ?? []);
  const [text, setText] = useState(saved);
  const [seen, setSeen] = useState(saved);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [mapping, setMapping] = useState(false);

  // When the daemon's saved parts change, show them. Typing alone never resets the box.
  if (saved !== seen) {
    setSeen(saved);
    setText(saved);
    setError(null);
  }

  const apply = async (next: PartConfig[]) => {
    setBusy(true);
    setError(null);
    try {
      await api.putSplits(controller.id, next);
    } catch (e) {
      setError(describeError(e));
    } finally {
      setBusy(false);
    }
  };

  const onApply = () => {
    const result = parseParts(text, controller.leds);
    if (!result.ok) {
      setError(result.error);
      return;
    }
    void apply(result.parts);
  };

  const rows = Math.min(10, Math.max(4, text.split('\n').length + 1));
  return (
    <section aria-label="Parts of this device" className="grid gap-3 border-t border-hairline pt-4">
      <h3 className="font-medium">Parts</h3>
      <p className="text-meta text-muted">
        {controller.name} has {plural(controller.leds, 'LED')}, numbered 1 to {controller.leds} along its headers. Split it into the fans and strips plugged into it: one
        part per line, as name, first LED, last LED, ring or strip. For a ring you can add top 4 (which LED is at the top) and clockwise or counter-clockwise; the tools below do that for you.
      </p>
      {controller.zones.length > 1 && (
        <p className="text-meta text-muted">
          Its headers: {controller.zones.map((z) => `${z.name} ${z.first + 1} to ${z.first + z.count}`).join(', ')}.
        </p>
      )}
      {mapping ? (
        <ChainMapper
          controller={controller}
          start={nextFreeLed(text, controller.leds)}
          onAdd={(part) => {
            setText((t) => appendPart(t, part));
            setError(null);
          }}
          onClose={() => setMapping(false)}
        />
      ) : (
        <div>
          <button type="button" className="btn" onClick={() => setMapping(true)}>
            Find where each part starts and ends
          </button>
        </div>
      )}
      <Field label="One part per line">
        {(id) => (
          <textarea
            id={id}
            className="field"
            style={{ height: 'auto', padding: '6px 8px', resize: 'vertical' }}
            rows={rows}
            value={text}
            spellCheck={false}
            placeholder={EXAMPLE}
            onChange={(e) => {
              setText(e.currentTarget.value);
              setError(null);
            }}
          />
        )}
      </Field>
      {error && (
        <p role="alert" className="border-l-2 border-fault pl-3 text-fault">
          {error}
        </p>
      )}
      <div className="flex flex-wrap gap-2">
        <button type="button" className="btn btn-primary" disabled={busy} onClick={onApply}>
          Apply
        </button>
        <button type="button" className="btn" disabled={busy || saved === ''} onClick={() => void apply([])}>
          Use as one device
        </button>
      </div>
      <p className="text-meta text-muted">To see which part is which, switch the other parts off with their Lit switch.</p>
      {parts && parts.length > 0 && <RingTools controller={controller} parts={parts} />}
    </section>
  );
}
