import { useEffect, useRef, useState } from 'react';
import { api } from '../api/client';
import { previewStore } from '../api/preview-store';
import type { Backend, Device } from '../api/types';
import { describeBackend, kindLabel, plural } from '../lib/format';
import { describeError, useToast } from '../state/toasts';
import { Lamp, PanelTitle, PlusIcon, Switch } from './ui';

interface Props {
  backends: Backend[];
  devices: Device[];
  selectedId: string | null;
  onSelect: (id: string) => void;
  onAdd: () => void;
}

export function DeviceList({ backends, devices, selectedId, onSelect, onAdd }: Props) {
  return (
    <section aria-labelledby="devices-title" className="pb-4">
      <PanelTitle id="devices-title">Devices</PanelTitle>
      {backends.length === 0 && <p className="px-4 pb-2 text-muted">No connections yet. Add one to find your hardware.</p>}
      {backends.map((b) => (
        <ConnectionGroup key={b.id} backend={b} devices={devices.filter((d) => d.backend === b.id)} selectedId={selectedId} onSelect={onSelect} />
      ))}
      <div className="px-4 pt-3">
        <button type="button" className="btn w-full" onClick={onAdd}>
          <PlusIcon />
          Add connection
        </button>
      </div>
    </section>
  );
}

function ConnectionGroup({ backend, devices, selectedId, onSelect }: { backend: Backend; devices: Device[]; selectedId: string | null; onSelect: (id: string) => void }) {
  const toast = useToast();
  const note = describeBackend(backend);
  const [confirming, setConfirming] = useState(false);
  const reset = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  useEffect(() => () => clearTimeout(reset.current), []);

  const remove = () => {
    if (!confirming) {
      setConfirming(true);
      reset.current = setTimeout(() => setConfirming(false), 4000);
      return;
    }
    clearTimeout(reset.current);
    api.removeBackend(backend.id).catch((e: unknown) => {
      setConfirming(false);
      toast(describeError(e));
    });
  };

  return (
    <div className="mt-1 border-t border-hairline pt-2 first-of-type:border-t-0">
      <div className="flex items-start gap-3 px-4 pt-1">
        <span className="mt-[5px]">
          <Lamp state={note.tone === 'ok' ? 'lit' : note.tone === 'wait' ? 'wait' : 'fault'} size={9} />
        </span>
        <div className="min-w-0 flex-1">
          <p className="truncate font-medium">{backend.id}</p>
          <p className="text-meta text-muted">
            {backend.kind === 'openrgb'
              ? `OpenRGB at ${backend.address ?? 'unknown address'}`
              : backend.kind === 'govee'
                ? 'Govee lights on your network'
                : 'Virtual devices for trying things out'}
          </p>
        </div>
        <button type="button" className={`btn btn-quiet ${confirming ? '!text-fault' : ''}`} onClick={remove} aria-label={`Remove connection ${backend.id}`}>
          {confirming ? 'Confirm remove' : 'Remove'}
        </button>
      </div>

      {note.tone === 'fault' && (
        <div className="mx-4 mt-2 border-l-2 border-fault pl-3" title={backend.message}>
          <p className="text-fault">{note.headline}</p>
          {note.hint && <p className="mt-0.5 text-meta text-muted">{note.hint}</p>}
        </div>
      )}
      {note.tone === 'wait' && <p className="px-4 pt-1 pl-[2.375rem] text-meta text-muted">{note.headline}</p>}
      {note.tone === 'ok' && devices.length === 0 && (
        <p className="px-4 pt-1 pl-[2.375rem] text-meta text-muted">{backend.kind === 'govee' ? backend.message : 'Connected, but it reports no devices.'}</p>
      )}

      <ul className="m-0 mt-1 list-none p-0">
        {devices.map((d) => (
          <DeviceRow key={d.id} device={d} selected={d.id === selectedId} onSelect={() => onSelect(d.id)} />
        ))}
      </ul>
    </div>
  );
}

function DeviceRow({ device, selected, onSelect }: { device: Device; selected: boolean; onSelect: () => void }) {
  const toast = useToast();
  const [on, setOn] = useState(device.enabled);
  useEffect(() => setOn(device.enabled), [device.enabled]);

  return (
    <li className={`relative flex items-center gap-2 pr-4 ${selected ? 'bg-raised' : 'hover:bg-raised/60'}`}>
      {selected && <span aria-hidden className="absolute inset-y-0 left-0 w-0.5 bg-lit" />}
      <button
        type="button"
        aria-pressed={selected}
        onClick={onSelect}
        className="flex min-w-0 flex-1 items-center gap-3 py-1.5 pl-4 text-left focus-visible:outline-offset-[-2px]"
      >
        <LiveChip id={device.id} enabled={device.enabled} />
        <span className="min-w-0">
          <span className={`block truncate ${selected ? 'font-medium text-lit' : device.enabled ? '' : 'text-muted'}`}>{device.name}</span>
          <span className="block truncate text-meta text-muted">
            {kindLabel(device.kind)}, {plural(device.leds.length, 'LED')}
          </span>
        </span>
      </button>
      <Switch
        label={`${device.name} on`}
        checked={on}
        onChange={(next) => {
          setOn(next);
          api.patchDevice(device.id, { enabled: next }).catch((e: unknown) => {
            setOn(!next);
            toast(describeError(e));
          });
        }}
      />
    </li>
  );
}

/** A lamp showing the average colour the device is being sent right now. */
function LiveChip({ id, enabled }: { id: string; enabled: boolean }) {
  const ref = useRef<HTMLSpanElement>(null);
  useEffect(() => {
    let last = '';
    const paint = () => {
      const el = ref.current;
      if (!el) return;
      const colours = previewStore.get()?.devices.get(id);
      let value = 'transparent';
      if (colours && colours.length >= 3) {
        let r = 0;
        let g = 0;
        let b = 0;
        const n = colours.length / 3;
        for (let i = 0; i < colours.length; i += 3) {
          r += colours[i]!;
          g += colours[i + 1]!;
          b += colours[i + 2]!;
        }
        value = `rgb(${Math.round(r / n)} ${Math.round(g / n)} ${Math.round(b / n)})`;
      }
      if (value === last) return;
      last = value;
      el.style.background = value;
      el.style.boxShadow = value === 'transparent' ? 'none' : `0 0 9px 1px color-mix(in srgb, ${value} 55%, transparent)`;
    };
    paint();
    // Ten updates a second is plenty for a small lamp.
    const timer = setInterval(paint, 100);
    return () => clearInterval(timer);
  }, [id]);
  return <span ref={ref} aria-hidden className={`lamp ${enabled ? '' : 'lamp-ring'}`} style={{ ['--lamp' as string]: '12px', border: enabled ? '1px solid rgb(255 255 255 / 0.25)' : undefined }} />;
}
