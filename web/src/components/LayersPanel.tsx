import { useMemo, useState } from 'react';
import { api } from '../api/client';
import type { BlendMode, Device, LayerPatch, LayerState } from '../api/types';
import { BLEND_MODES, describeTargets, percent, pickLayer, stepPosition, targetChoices, toggleTarget } from '../lib/layers';
import { describeError, useToast } from '../state/toasts';
import { useHeldValue } from '../state/useHeldValue';
import { useThrottled } from '../state/useThrottled';
import { Fader, Field, PanelTitle, PlusIcon, Switch } from './ui';

const MAX_LAYERS = 16;

/**
 * The stack of effects. Each layer is an effect laid over the ones below it, with a blend mode and
 * an opacity, and it can be aimed at some devices only. The list reads top first, like layers in a
 * design tool. The layer picked here is the one the effect list and settings on the page change.
 */
export function LayersPanel({
  layers,
  devices,
  selectedId,
  onSelect,
}: {
  layers: LayerState[];
  devices: Pick<Device, 'id' | 'name' | 'controller'>[];
  selectedId: number | null;
  onSelect: (id: number) => void;
}) {
  const toast = useToast();
  const choices = useMemo(() => targetChoices(devices), [devices]);
  const selected = pickLayer(layers, selectedId);
  const fail = (e: unknown) => toast(describeError(e));

  const add = () => {
    api
      .addLayer('solid')
      .then(onSelect)
      .catch(fail);
  };

  return (
    <section aria-labelledby="layers-title" className="border-b border-hairline pb-3">
      <PanelTitle
        id="layers-title"
        aside={
          <button type="button" className="btn btn-quiet inline-flex items-center gap-1.5" disabled={layers.length >= MAX_LAYERS} onClick={add}>
            <PlusIcon />
            Add layer
          </button>
        }
      >
        Layers
      </PanelTitle>
      <ul aria-label="Layers, top first" className="m-0 list-none p-0">
        {[...layers].reverse().map((layer) => {
          const on = layer.id === selected?.id;
          const blend = BLEND_MODES.find((b) => b.value === layer.blend)?.label ?? layer.blend;
          return (
            <li key={layer.id} className={`flex items-center gap-3 pr-4 ${on ? 'bg-raised' : 'hover:bg-raised/60'}`}>
              <label className="relative flex min-w-0 flex-1 cursor-pointer flex-col px-4 py-1.5 has-[:focus-visible]:outline-2 has-[:focus-visible]:-outline-offset-2 has-[:focus-visible]:outline-lit">
                <input type="radio" name="layer" className="sr-only" checked={on} onChange={() => onSelect(layer.id)} />
                <span className={`truncate ${on ? 'font-medium text-lit' : layer.enabled ? '' : 'text-muted line-through'}`}>{layer.name}</span>
                <span className="truncate text-meta text-muted">
                  {layer.effect.name} · {blend} {percent(layer.opacity)}% · {describeTargets(layer.targets, choices)}
                </span>
              </label>
              <Switch label={`${layer.name}: shown`} checked={layer.enabled} onChange={(enabled) => api.patchLayer(layer.id, { enabled }).catch(fail)} />
            </li>
          );
        })}
      </ul>
      {selected && <LayerDetails key={selected.id} layer={selected} layers={layers} choices={choices} onSelect={onSelect} />}
    </section>
  );
}

function LayerDetails({
  layer,
  layers,
  choices,
  onSelect,
}: {
  layer: LayerState;
  layers: LayerState[];
  choices: { id: string; label: string }[];
  onSelect: (id: number) => void;
}) {
  const toast = useToast();
  const fail = (e: unknown) => toast(describeError(e));
  const patch = (p: LayerPatch) => api.patchLayer(layer.id, p).catch(fail);

  const [name, setName] = useState(layer.name);
  const [seenName, setSeenName] = useState(layer.name);
  if (layer.name !== seenName) {
    setSeenName(layer.name);
    setName(layer.name);
  }
  const commitName = () => {
    const next = name.trim();
    if (next === '' || next === layer.name) {
      setName(layer.name);
      return;
    }
    void patch({ name: next });
  };

  const [opacity, setOpacity] = useHeldValue(percent(layer.opacity));
  const send = useThrottled((value: number) => void patch({ opacity: value / 100 }), 60);

  const up = stepPosition(layers, layer.id, 'up');
  const down = stepPosition(layers, layer.id, 'down');
  const [sure, setSure] = useState(false);

  return (
    <div className="grid gap-3 px-4 pt-3" aria-label={`Settings of ${layer.name}`} role="group">
      <Field label="Name">
        {(id) => (
          <input
            id={id}
            className="field"
            value={name}
            maxLength={40}
            onChange={(e) => setName(e.currentTarget.value)}
            onBlur={commitName}
            onKeyDown={(e) => {
              if (e.key === 'Enter') e.currentTarget.blur();
              if (e.key === 'Escape') setName(layer.name);
            }}
          />
        )}
      </Field>
      <Field label="Blend">
        {(id) => (
          <select
            id={id}
            className="field"
            value={layer.blend}
            title={BLEND_MODES.find((b) => b.value === layer.blend)?.hint}
            onChange={(e) => void patch({ blend: e.currentTarget.value as BlendMode })}
          >
            {BLEND_MODES.map((b) => (
              <option key={b.value} value={b.value} title={b.hint}>
                {b.label}
              </option>
            ))}
          </select>
        )}
      </Field>
      <Fader
        label="Opacity"
        value={opacity}
        min={0}
        max={100}
        step={1}
        display={`${opacity}%`}
        onChange={(v) => {
          setOpacity(v);
          send.call(v);
        }}
      />

      <fieldset className="grid gap-1">
        <legend className="mb-1 text-muted">Shows on</legend>
        <label className="flex items-center gap-2">
          <input type="radio" name={`aim-${layer.id}`} checked={layer.targets.length === 0} onChange={() => void patch({ targets: [] })} />
          All devices
        </label>
        <label className="flex items-center gap-2">
          <input
            type="radio"
            name={`aim-${layer.id}`}
            checked={layer.targets.length > 0}
            disabled={choices.length === 0}
            onChange={() => choices[0] && void patch({ targets: [choices[0].id] })}
          />
          Only the devices I choose
        </label>
        {layer.targets.length > 0 && (
          <div className="ml-6 grid gap-1 border-l border-hairline pl-3" role="group" aria-label="Devices this layer shows on">
            {choices.map((c) => (
              <label key={c.id} className="flex items-center gap-2">
                <input
                  type="checkbox"
                  checked={layer.targets.includes(c.id)}
                  onChange={() => {
                    const next = toggleTarget(layer.targets, c.id);
                    // Nothing chosen would mean "every device", so the last one cannot be unticked.
                    if (next.length > 0) void patch({ targets: next });
                  }}
                />
                <span className="truncate">{c.label}</span>
              </label>
            ))}
            {layer.targets.filter((t) => !choices.some((c) => c.id === t)).map((t) => (
              <p key={t} className="text-meta text-muted">
                {t} is not connected right now.
              </p>
            ))}
          </div>
        )}
        <p className="text-meta text-muted">A device that no layer shows on stays dark.</p>
      </fieldset>

      <div className="flex flex-wrap gap-2">
        <button type="button" className="btn" disabled={up === null} aria-label={`Move ${layer.name} up`} onClick={() => up !== null && void api.moveLayer(layer.id, up).catch(fail)}>
          Move up
        </button>
        <button type="button" className="btn" disabled={down === null} aria-label={`Move ${layer.name} down`} onClick={() => down !== null && void api.moveLayer(layer.id, down).catch(fail)}>
          Move down
        </button>
        <button
          type="button"
          className="btn btn-quiet"
          disabled={layers.length <= 1}
          onClick={() => {
            if (!sure) {
              setSure(true);
              setTimeout(() => setSure(false), 3000);
              return;
            }
            // Afterwards the picked layer is the one below it, or the one above if it was the bottom.
            const at = layers.findIndex((l) => l.id === layer.id);
            const neighbour = layers[at - 1] ?? layers[at + 1];
            api
              .deleteLayer(layer.id)
              .then(() => neighbour && onSelect(neighbour.id))
              .catch(fail);
          }}
        >
          {sure ? 'Really remove it?' : 'Remove'}
        </button>
      </div>
    </div>
  );
}
