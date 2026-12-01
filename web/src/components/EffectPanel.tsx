import { useRef, useState } from 'react';
import { api } from '../api/client';
import type { AudioStatus, EffectState, ImageInfo, ParamSpec, ParamValue, ScriptInfo } from '../api/types';
import { describeError, useToast } from '../state/toasts';
import { useHeldValue } from '../state/useHeldValue';
import { useThrottled } from '../state/useThrottled';
import { AudioBlock } from './AudioBlock';
import { PictureControl } from './PictureControl';
import { ScriptControl } from './ScriptControl';
import { Fader, PanelTitle, Switch } from './ui';

export function EffectPanel({
  effect,
  images,
  scripts,
  onEditScript,
  audio,
  layerId,
  layerName,
}: {
  effect: EffectState;
  images: ImageInfo[];
  scripts: ScriptInfo[];
  onEditScript: (name: string) => void;
  audio?: AudioStatus;
  layerId?: number;
  layerName?: string;
}) {
  const toast = useToast();

  // Parameters changed within one throttle window travel together, so a quick hop between two
  // controls never loses the first one's last value.
  const pending = useRef<Record<string, ParamValue>>({});
  const flush = useThrottled(() => {
    const params = pending.current;
    pending.current = {};
    if (Object.keys(params).length > 0) api.setParams(params, layerId).catch((e: unknown) => toast(describeError(e)));
  }, 60);
  const change = (property: string, value: ParamValue) => {
    pending.current[property] = value;
    flush.call();
  };

  return (
    <section aria-labelledby="effect-title" className="border-b border-hairline pb-4">
      <PanelTitle
        id="effect-title"
        aside={
          <button
            type="button"
            className="btn btn-quiet"
            onClick={() => {
              api.setEffect(effect.id, undefined, layerId).catch((e: unknown) => toast(describeError(e)));
            }}
          >
            Reset
          </button>
        }
      >
        {effect.name}
      </PanelTitle>
      {layerName && <p className="px-4 text-meta text-muted">Settings of the layer “{layerName}”.</p>}
      <div className="grid gap-4 px-4 pt-1">
        {effect.specs.length === 0 && <p className="text-muted">This effect has no settings.</p>}
        {effect.specs.map((spec) => (
          <ParamControl
            key={`${layerId ?? 'base'}:${effect.id}:${spec.property}`}
            spec={spec}
            value={effect.values[spec.property]}
            images={images}
            scripts={scripts}
            onEditScript={onEditScript}
            onChange={(v) => change(spec.property, v)}
          />
        ))}
      </div>
      {effect.audio && <AudioBlock audio={audio} />}
    </section>
  );
}

function ParamControl({
  spec,
  value,
  images,
  scripts,
  onEditScript,
  onChange,
}: {
  spec: ParamSpec;
  value: ParamValue | undefined;
  images: ImageInfo[];
  scripts: ScriptInfo[];
  onEditScript: (name: string) => void;
  onChange: (value: ParamValue) => void;
}) {
  switch (spec.type) {
    case 'number':
    case 'hue':
      return <NumberControl spec={spec} value={typeof value === 'number' ? value : spec.default} onChange={onChange} />;
    case 'boolean':
      return <BooleanControl spec={spec} value={typeof value === 'boolean' ? value : spec.default} onChange={onChange} />;
    case 'color':
      return <ColorControl spec={spec} value={typeof value === 'string' ? value : spec.default} onChange={onChange} />;
    case 'list':
      return <ListControl spec={spec} value={typeof value === 'string' ? value : spec.default} onChange={onChange} />;
    case 'image':
      return <PictureControl spec={spec} value={typeof value === 'string' ? value : spec.default} images={images} onChange={onChange} />;
    case 'script':
      return <ScriptControl spec={spec} value={typeof value === 'string' ? value : spec.default} scripts={scripts} onChange={onChange} onEdit={onEditScript} />;
    case 'textfield':
      return <TextControl spec={spec} value={typeof value === 'string' ? value : spec.default} onChange={onChange} />;
  }
}

function NumberControl({ spec, value, onChange }: { spec: Extract<ParamSpec, { type: 'number' | 'hue' }>; value: number; onChange: (v: number) => void }) {
  const [shown, setShown] = useHeldValue(value);
  const hue = spec.type === 'hue';
  const step = hue ? 1 : spec.max - spec.min <= 20 ? 0.1 : 1;
  return (
    <Fader
      label={spec.label}
      value={shown}
      min={spec.min}
      max={spec.max}
      step={step}
      track={hue ? 'hue' : 'plain'}
      display={hue ? `${Math.round(shown)}°` : undefined}
      hint={spec.tooltip}
      onChange={(v) => {
        setShown(v);
        onChange(v);
      }}
    />
  );
}

function BooleanControl({ spec, value, onChange }: { spec: Extract<ParamSpec, { type: 'boolean' }>; value: boolean; onChange: (v: boolean) => void }) {
  const [shown, setShown] = useHeldValue(value);
  return (
    <div className="flex items-center justify-between gap-3" title={spec.tooltip}>
      <span className="text-muted">{spec.label}</span>
      <Switch
        label={spec.label}
        checked={shown}
        onChange={(on) => {
          setShown(on);
          onChange(on);
        }}
      />
    </div>
  );
}

const HEX = /^#?([0-9a-f]{6})$/i;

function ColorControl({ spec, value, onChange }: { spec: Extract<ParamSpec, { type: 'color' }>; value: string; onChange: (v: string) => void }) {
  const [shown, setShown] = useHeldValue(value.toLowerCase());
  const [text, setText] = useState<string | null>(null);
  const commit = (hex: string) => {
    setShown(hex);
    onChange(hex);
  };
  const typed = text ?? shown;
  const invalid = text !== null && !HEX.test(text.trim());
  return (
    <div title={spec.tooltip}>
      <span className="mb-1 block text-muted">{spec.label}</span>
      <div className="flex items-center gap-2">
        <label className="relative block h-[30px] w-10 shrink-0 cursor-pointer overflow-hidden rounded-control border border-hairline has-[:focus-visible]:outline-2 has-[:focus-visible]:outline-offset-2 has-[:focus-visible]:outline-lit">
          <span className="sr-only">{spec.label}, colour picker</span>
          <input
            type="color"
            value={HEX.test(shown) ? (shown.startsWith('#') ? shown : `#${shown}`) : '#000000'}
            onChange={(e) => {
              setText(null);
              commit(e.currentTarget.value);
            }}
            className="absolute -inset-2 h-[calc(100%+16px)] w-[calc(100%+16px)] cursor-pointer border-0 bg-transparent p-0"
          />
        </label>
        <input
          type="text"
          className="field"
          aria-label={`${spec.label}, hex value`}
          aria-invalid={invalid}
          spellCheck={false}
          maxLength={7}
          value={typed}
          style={invalid ? { borderColor: 'var(--color-fault)' } : undefined}
          onChange={(e) => {
            const raw = e.currentTarget.value;
            setText(raw);
            const m = HEX.exec(raw.trim());
            if (m) commit(`#${m[1]!.toLowerCase()}`);
          }}
          onBlur={() => setText(null)}
        />
      </div>
    </div>
  );
}

function ListControl({ spec, value, onChange }: { spec: Extract<ParamSpec, { type: 'list' }>; value: string; onChange: (v: string) => void }) {
  const [shown, setShown] = useHeldValue(value);
  return (
    <label className="block" title={spec.tooltip}>
      <span className="mb-1 block text-muted">{spec.label}</span>
      <select
        className="field"
        value={shown}
        onChange={(e) => {
          setShown(e.currentTarget.value);
          onChange(e.currentTarget.value);
        }}
      >
        {spec.values.map((v) => (
          <option key={v} value={v}>
            {v}
          </option>
        ))}
      </select>
    </label>
  );
}

function TextControl({ spec, value, onChange }: { spec: Extract<ParamSpec, { type: 'textfield' }>; value: string; onChange: (v: string) => void }) {
  const [shown, setShown] = useHeldValue(value, 1200);
  return (
    <label className="block" title={spec.tooltip}>
      <span className="mb-1 block text-muted">{spec.label}</span>
      <input
        type="text"
        className="field"
        value={shown}
        onChange={(e) => {
          setShown(e.currentTarget.value);
          onChange(e.currentTarget.value);
        }}
      />
    </label>
  );
}
