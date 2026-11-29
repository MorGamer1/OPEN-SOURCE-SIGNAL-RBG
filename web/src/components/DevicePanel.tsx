import { useState } from 'react';
import { api } from '../api/client';
import type { DaemonState, Device, Placement } from '../api/types';
import { fixed, kindLabel, plural } from '../lib/format';
import { COORD_LIMIT, clampPlacement, scaleToSlider, sliderToScale } from '../lib/geometry';
import { describeError, useToast } from '../state/toasts';
import { useHeldValue } from '../state/useHeldValue';
import type { LayoutEditing } from '../state/useLayoutEditing';
import { useThrottled } from '../state/useThrottled';
import { PartsEditor } from './PartsEditor';
import { Fader, Field, PanelTitle, Switch } from './ui';

export function DevicePanel({
  device,
  placement,
  editing,
  splits,
}: {
  device: Device | null;
  placement: Placement | null;
  editing: LayoutEditing;
  splits: DaemonState['splits'];
}) {
  return (
    <section aria-labelledby="device-title" className="pb-6">
      {device && placement ? (
        <Selected device={device} placement={placement} editing={editing} splits={splits} />
      ) : (
        <>
          <PanelTitle id="device-title">Device</PanelTitle>
          <p className="px-4 text-muted">Select a device on the plot or in the list to move and resize it.</p>
        </>
      )}
    </section>
  );
}

function Selected({ device, placement, editing, splits }: { device: Device; placement: Placement; editing: LayoutEditing; splits: DaemonState['splits'] }) {
  const toast = useToast();
  const fail = (e: unknown) => toast(describeError(e));

  const [brightness, setBrightness] = useHeldValue(device.brightness);
  const [enabled, setEnabled] = useHeldValue(device.enabled);
  const sendBrightness = useThrottled((b: number) => {
    api.patchDevice(device.id, { brightness: b }).catch(fail);
  }, 60);

  const place = (next: Partial<Placement>) => {
    const p = clampPlacement({ ...placement, ...next });
    editing.begin(device.id);
    editing.change(device.id, p);
    editing.end(device.id);
  };

  return (
    <>
      <PanelTitle id="device-title">{device.name}</PanelTitle>
      <p className="-mt-1 px-4 pb-3 text-meta text-muted">
        {kindLabel(device.kind)} from {device.vendor}, {plural(device.leds.length, 'LED')}, on {device.backend}
      </p>
      <div className="grid gap-4 px-4">
        <div className="flex items-center justify-between gap-3">
          <span className="text-muted">Lit</span>
          <Switch
            label={`${device.name} on`}
            checked={enabled}
            onChange={(on) => {
              setEnabled(on);
              api.patchDevice(device.id, { enabled: on }).catch(fail);
            }}
          />
        </div>

        <div className="grid grid-cols-2 gap-3">
          <Field label="X">{(id) => <NumberBox id={id} value={placement.x} min={-COORD_LIMIT} max={COORD_LIMIT} onCommit={(x) => place({ x })} />}</Field>
          <Field label="Y">{(id) => <NumberBox id={id} value={placement.y} min={-COORD_LIMIT} max={COORD_LIMIT} onCommit={(y) => place({ y })} />}</Field>
        </div>

        <Fader
          label="Size"
          value={scaleToSlider(placement.scale)}
          min={0}
          max={1}
          step={0.002}
          display={fixed(placement.scale, placement.scale >= 10 ? 0 : 2)}
          hint="Canvas pixels per LED"
          onChange={(t) => place({ scale: sliderToScale(t) })}
        />

        <Fader
          label="Brightness"
          value={Math.round(brightness * 100)}
          min={0}
          max={100}
          step={1}
          display={`${Math.round(brightness * 100)}%`}
          hint="Brightness of this device only, on top of the master"
          onChange={(v) => {
            setBrightness(v / 100);
            sendBrightness.call(v / 100);
          }}
        />

        {device.controller && <PartsEditor key={device.controller.id} controller={device.controller} parts={splits[device.controller.id]} />}
      </div>
    </>
  );
}

/** A number field that lets you type "-" or "1." on the way to a value, and steps with the arrow keys. */
function NumberBox({ id, value, min, max, onCommit }: { id: string; value: number; min: number; max: number; onCommit: (value: number) => void }) {
  const [text, setText] = useState<string | null>(null);
  const shown = text ?? String(Math.round(value * 100) / 100);
  return (
    <input
      id={id}
      className="field"
      inputMode="decimal"
      value={shown}
      onChange={(e) => {
        const raw = e.currentTarget.value;
        setText(raw);
        const n = Number(raw);
        if (raw.trim() !== '' && Number.isFinite(n)) onCommit(Math.min(max, Math.max(min, n)));
      }}
      onKeyDown={(e) => {
        if (e.key !== 'ArrowUp' && e.key !== 'ArrowDown') return;
        e.preventDefault();
        const step = (e.shiftKey ? 10 : 1) * (e.key === 'ArrowUp' ? 1 : -1);
        setText(null);
        onCommit(Math.min(max, Math.max(min, Math.round(value) + step)));
      }}
      onBlur={() => setText(null)}
    />
  );
}
