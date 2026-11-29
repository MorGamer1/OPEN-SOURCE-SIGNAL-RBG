import { useId, type CSSProperties, type ReactNode } from 'react';
import { fixed } from '../lib/format';

type Css = CSSProperties & Record<`--${string}`, string | number>;

/** A small light that says state. `color` makes it show a device's real output. */
export function Lamp({ state, size = 10, color }: { state: 'lit' | 'ring' | 'wait' | 'fault'; size?: number; color?: string }) {
  const style: Css = { '--lamp': `${size}px` };
  if (color) {
    style.background = color;
    style.boxShadow = `0 0 ${size}px 1px color-mix(in srgb, ${color} 55%, transparent)`;
  }
  return <span aria-hidden className={`lamp ${color ? '' : `lamp-${state}`}`} style={style} />;
}

export function Switch({ checked, onChange, label }: { checked: boolean; onChange: (on: boolean) => void; label: string }) {
  return (
    <input
      type="checkbox"
      role="switch"
      className="switch"
      aria-label={label}
      checked={checked}
      onChange={(e) => onChange(e.currentTarget.checked)}
    />
  );
}

interface FaderProps {
  label: string;
  value: number;
  min: number;
  max: number;
  step: number;
  onChange: (value: number) => void;
  /** Text shown beside the label. Defaults to the plain number. */
  display?: string;
  hint?: string;
  track?: 'plain' | 'hue';
}

/** Label and value on one line, the fader under it. */
export function Fader({ label, value, min, max, step, onChange, display, hint, track = 'plain' }: FaderProps) {
  const id = useId();
  const pct = max > min ? ((value - min) / (max - min)) * 100 : 0;
  return (
    <div title={hint}>
      <div className="flex items-baseline justify-between gap-3">
        <label htmlFor={id} className="text-muted">
          {label}
        </label>
        <output htmlFor={id} className="text-text">
          {display ?? fixed(value, step < 1 ? 1 : 0)}
        </output>
      </div>
      <input
        id={id}
        type="range"
        className={track === 'hue' ? 'fader fader-hue' : 'fader'}
        style={{ '--p': `${pct}%` } as Css}
        min={min}
        max={max}
        step={step}
        value={value}
        onChange={(e) => onChange(Number(e.currentTarget.value))}
      />
    </div>
  );
}

/** A label wired to the control it labels. `children` receives the id to put on that control. */
export function Field({ label, children }: { label: string; children: (id: string) => ReactNode }) {
  const id = useId();
  return (
    <div>
      <label htmlFor={id} className="mb-1 block text-muted">
        {label}
      </label>
      {children(id)}
    </div>
  );
}

/** Heading of a rail section. */
export function PanelTitle({ id, children, aside }: { id: string; children: ReactNode; aside?: ReactNode }) {
  return (
    <div className="flex items-center justify-between gap-3 px-4 pt-4 pb-2">
      <h2 id={id} className="text-title font-semibold">
        {children}
      </h2>
      {aside}
    </div>
  );
}

export function PlusIcon() {
  return (
    <svg aria-hidden width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" strokeWidth="1.5">
      <path d="M6 1.5v9M1.5 6h9" />
    </svg>
  );
}

export function GearIcon() {
  return (
    <svg aria-hidden width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.4">
      <circle cx="8" cy="8" r="2.2" />
      <path d="M8 1.5v2M8 12.5v2M1.5 8h2M12.5 8h2M3.4 3.4l1.4 1.4M11.2 11.2l1.4 1.4M12.6 3.4l-1.4 1.4M4.8 11.2l-1.4 1.4" />
    </svg>
  );
}
