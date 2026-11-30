import { useEffect, useState } from 'react';
import type { ControllerRef, PartShape } from '../api/types';
import { plural } from '../lib/format';
import { useLocate } from '../state/useLocate';
import { Fader, Field } from './ui';

type Mode = 'span' | 'one';

/**
 * Finds where each fan, cooler and strip starts and ends on a lighting header. The header's LEDs
 * are one long list; this lights some of them (and turns the rest of the device off) so you can
 * see which physical thing they are, and add each one as a part as you go.
 *
 * It drives the real lights, so it only exists while it is open, and it lets go when it closes.
 */
export function ChainMapper({
  controller,
  start,
  onAdd,
  onClose,
}: {
  controller: ControllerRef;
  /** The first LED no part has taken yet, counted from 1. `undefined` while the list has a mistake. */
  start: number | undefined;
  onAdd: (part: { name: string; from: number; to: number; shape: PartShape }) => void;
  onClose: () => void;
}) {
  const locate = useLocate(controller.id);
  const [zone, setZone] = useState(-1); // -1: the whole device
  const picked = controller.zones[zone];
  const lo = picked ? picked.first + 1 : 1;
  const hi = picked ? picked.first + picked.count : controller.leds;

  const [pos, setPos] = useState(() => Math.min(Math.max(start ?? 1, 1), controller.leds));
  const [mode, setMode] = useState<Mode>('span');
  const [name, setName] = useState('');
  const [shape, setShape] = useState<PartShape>('ring');

  const at = Math.min(Math.max(pos, lo), hi);
  // Where the part being found begins: after the last one added, but never before this header.
  const from = Math.max(start ?? lo, lo);
  const spanFrom = mode === 'span' && from <= at ? from : at;

  useEffect(() => {
    locate.show({ first: spanFrom - 1, count: at - spanFrom + 1 });
  }, [locate.show, spanFrom, at]);

  const step = (by: number) => setPos(Math.min(Math.max(at + by, lo), hi));
  const canAdd = start !== undefined && from <= at && name.trim() !== '';

  const add = () => {
    if (!canAdd) return;
    onAdd({ name: name.trim(), from, to: at, shape });
    setName('');
    setPos(Math.min(at + 1, hi));
  };

  return (
    <section aria-label="Find where the parts are" className="grid gap-3 border border-hairline p-3">
      <h4 className="font-medium">Find where each part starts and ends</h4>
      <p className="text-meta text-muted">
        Move along the LEDs and look at your PC: only the LEDs you point at stay on, the rest of this device goes dark. Stop where a fan, the cooler or the strip ends,
        give it a name and add it. Then go on to the next one.
      </p>

      {controller.zones.length > 1 && (
        <Field label="Look at">
          {(id) => (
            <select id={id} className="field" value={zone} onChange={(e) => setZone(Number(e.currentTarget.value))}>
              <option value={-1}>All {plural(controller.leds, 'LED')}</option>
              {controller.zones.map((z, i) => (
                <option key={z.name} value={i}>
                  {z.name}: LEDs {z.first + 1} to {z.first + z.count}
                </option>
              ))}
            </select>
          )}
        </Field>
      )}

      <fieldset className="grid gap-1">
        <legend className="mb-1 text-muted">Light</legend>
        <label className="flex items-center gap-2">
          <input type="radio" name="chain-mode" checked={mode === 'span'} onChange={() => setMode('span')} />
          <span>
            Everything from LED {Math.min(from, at)} up to this one <span className="text-muted">(the part so far)</span>
          </span>
        </label>
        <label className="flex items-center gap-2">
          <input type="radio" name="chain-mode" checked={mode === 'one'} onChange={() => setMode('one')} />
          <span>Only this LED</span>
        </label>
      </fieldset>

      <Fader label="LED" value={at} min={lo} max={hi} step={1} onChange={setPos} display={`${at} of ${hi}`} />
      <div className="flex flex-wrap gap-2">
        {[-10, -1, 1, 10].map((by) => (
          <button key={by} type="button" className="btn" disabled={by < 0 ? at <= lo : at >= hi} onClick={() => step(by)}>
            {by > 0 ? `+${by}` : `−${-by}`}
          </button>
        ))}
      </div>

      <div className="grid gap-2 border-t border-hairline pt-3">
        <Field label="Name of the part">
          {(id) => (
            <input
              id={id}
              className="field"
              value={name}
              placeholder="Fan 1"
              maxLength={40}
              onChange={(e) => setName(e.currentTarget.value)}
              onKeyDown={(e) => e.key === 'Enter' && add()}
            />
          )}
        </Field>
        <Field label="Shape">
          {(id) => (
            <select id={id} className="field" value={shape} onChange={(e) => setShape(e.currentTarget.value as PartShape)}>
              <option value="ring">Ring (a fan or the pump)</option>
              <option value="strip">Strip (a row of LEDs)</option>
            </select>
          )}
        </Field>
        <button type="button" className="btn btn-primary" disabled={!canAdd} onClick={add}>
          {canAdd ? `Add it as LEDs ${from} to ${at}` : 'Add it to the list'}
        </button>
        {start === undefined && <p className="text-meta text-muted">The list below has a mistake. Fix it, and this works out where the next part begins.</p>}
        {start !== undefined && from > at && <p className="text-meta text-muted">The next part starts at LED {from}. Move forward to where it ends.</p>}
      </div>

      {locate.error && (
        <p role="alert" className="border-l-2 border-fault pl-3 text-fault">
          {locate.error}
        </p>
      )}
      <div className="flex flex-wrap items-center gap-2">
        <button type="button" className="btn" onClick={onClose}>
          Done, give the lights back
        </button>
        <span className="text-meta text-muted">It lets go by itself after a few seconds if this page is closed.</span>
      </div>
    </section>
  );
}
