import { useEffect, useMemo, useRef, useState } from 'react';
import { api } from './api/client';
import type { DaemonState } from './api/types';
import { ConnectionDialog, type ConnectionKind } from './components/ConnectionDialog';
import { DeviceList } from './components/DeviceList';
import { SavedList } from './components/SavedList';
import { DevicePanel } from './components/DevicePanel';
import { EffectList } from './components/EffectList';
import { EffectPanel } from './components/EffectPanel';
import { LayersPanel } from './components/LayersPanel';
import { ScriptEditor } from './components/ScriptEditor';
import { ScriptsPanel } from './components/ScriptsPanel';
import { Plot } from './components/Plot';
import type { PlotDevice } from './components/plotRender';
import { TopBar } from './components/TopBar';
import { Lamp } from './components/ui';
import { describeError, useToast } from './state/toasts';
import { useDaemon, useEffectCatalogue, type Link } from './state/useDaemon';
import { useLayoutEditing } from './state/useLayoutEditing';
import { pickLayer } from './lib/layers';

const NO_DEVICES: DaemonState['devices'] = [];

export default function App() {
  const { state, link } = useDaemon();
  const effects = useEffectCatalogue();
  const toast = useToast();
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [dialog, setDialog] = useState<ConnectionKind | null>(null);
  const [layerId, setLayerId] = useState<number | null>(null);
  const [editingScript, setEditingScript] = useState<string | null>(null);
  const editing = useLayoutEditing(state?.devices ?? NO_DEVICES);

  // Remember which physical device the selection belongs to: when it is split into parts (or put
  // back together) its id changes, and the panel should stay on it instead of going blank.
  const selectedController = useRef<string | null>(null);
  useEffect(() => {
    const current = state?.devices.find((d) => d.id === selectedId);
    if (current) selectedController.current = current.controller?.id ?? null;
  }, [state, selectedId]);

  useEffect(() => {
    if (selectedId && state && !state.devices.some((d) => d.id === selectedId)) {
      const sameDevice = selectedController.current ? state.devices.find((d) => d.controller?.id === selectedController.current) : undefined;
      setSelectedId(sameDevice?.id ?? null);
    }
  }, [state, selectedId]);

  const devices = state?.devices ?? NO_DEVICES;
  const { placementOf } = editing;
  const plotDevices = useMemo<PlotDevice[]>(
    () => devices.map((d) => ({ id: d.id, name: d.name, leds: d.leds, grid: d.grid, placement: placementOf(d), enabled: d.enabled })),
    [devices, placementOf],
  );

  if (!state) return <Offline link={link} />;

  const selected = devices.find((d) => d.id === selectedId) ?? null;
  const layers = state.layers ?? [];
  // The layer the effect list and settings change: the one picked, or the bottom one.
  const layer = pickLayer(layers, layerId);
  const layerEffect = layer?.effect ?? state.effect;
  // Makes the picked layer run a script.
  const runScript = (name: string) => {
    api.setEffect('script', { script: name }, layer?.id).catch((e: unknown) => toast(describeError(e)));
  };
  const empty = devices.length === 0;

  return (
    <div className="flex min-h-dvh flex-col wide:h-dvh wide:overflow-hidden">
      <TopBar state={state} link={link} />

      <main className="grid min-h-0 flex-1 grid-cols-1 md:grid-cols-2 wide:grid-cols-[17.5rem_minmax(0,1fr)_21rem]">
        <section aria-label="Light plot" className="order-1 flex min-h-0 min-w-0 flex-col p-4 md:order-none md:col-span-2 wide:col-span-1 wide:col-start-2 wide:row-start-1 wide:p-5">
          <Plot
            canvas={state.canvas}
            devices={plotDevices}
            selectedId={selectedId}
            onSelect={setSelectedId}
            editing={editing}
            empty={
              empty ? (
                <div className="max-w-sm border border-hairline bg-panel/95 p-5 text-left">
                  <h2 className="text-title font-semibold">Nothing to light up yet</h2>
                  <p className="mt-1 text-muted">
                    Connect to an OpenRGB server to find your hardware, add Govee lights, or add virtual devices to try effects and layouts first.
                  </p>
                  <div className="mt-4 flex flex-wrap gap-2">
                    <button type="button" className="btn btn-primary" onClick={() => setDialog('openrgb')}>
                      Connect to OpenRGB
                    </button>
                    <button type="button" className="btn" onClick={() => setDialog('govee')}>
                      Add Govee lights
                    </button>
                    <button type="button" className="btn" onClick={() => setDialog('sim')}>
                      Add virtual devices
                    </button>
                  </div>
                </div>
              ) : undefined
            }
          />
        </section>

        {/* Below md these wrappers dissolve (`contents`) so that the five blocks can be ordered freely:
            plot, the selected device, effects, effect settings, devices. From md up they are the two side columns. */}
        <div className="contents md:block md:min-h-0 md:border-t md:border-r md:border-hairline md:bg-panel wide:col-start-1 wide:row-start-1 wide:overflow-y-auto wide:border-t-0">
          <div className="order-3 border-t border-hairline bg-panel md:order-none md:border-t-0 md:bg-transparent">
            <LayersPanel layers={layers} devices={devices} selectedId={layer?.id ?? null} onSelect={setLayerId} />
          </div>
          <div className="order-3 border-t border-hairline bg-panel md:order-none md:border-t-0 md:bg-transparent">
            <EffectList
              effects={effects}
              currentId={layerEffect.id}
              onSelect={(id) => {
                api.setEffect(id, undefined, layer?.id).catch((e: unknown) => toast(describeError(e)));
              }}
            />
          </div>
          <div className="order-5 border-t border-hairline bg-panel md:order-none md:border-t-0 md:bg-transparent">
            <ScriptsPanel scripts={state.scripts ?? []} onEdit={setEditingScript} onUse={runScript} />
          </div>
          <div className="order-5 border-t border-hairline bg-panel md:order-none md:border-t-0 md:bg-transparent">
            <DeviceList backends={state.backends} devices={devices} selectedId={selectedId} onSelect={setSelectedId} onAdd={() => setDialog('openrgb')} />
          </div>
          <div className="order-6 border-t border-hairline bg-panel md:order-none md:border-t md:bg-transparent">
            <SavedList
              title="Presets"
              noun="preset"
              hint="A look: all the layers with their settings, and the master brightness and gamma."
              items={(state.presets ?? []).map((p) => ({ name: p.name, detail: `${p.layers > 1 ? `${p.layers} layers` : (effects.find((e) => e.id === p.effect)?.name ?? p.effect)}, ${Math.round(p.brightness * 100)}%` }))}
              onSave={api.savePreset}
              onApply={api.applyPreset}
              onDelete={api.deletePreset}
            />
          </div>
          <div className="order-7 border-t border-hairline bg-panel md:order-none md:border-t md:bg-transparent">
            <SavedList
              title="Layouts"
              noun="layout"
              hint="Where every device sits on the plot, which are lit, and how devices are split into parts."
              items={(state.layouts ?? []).map((l) => ({ name: l.name, detail: `${l.devices} placed${l.parts > 0 ? `, ${l.parts} parts` : ''}` }))}
              onSave={api.saveLayout}
              onApply={api.applyLayout}
              onDelete={api.deleteLayout}
            />
          </div>
        </div>

        <div className="contents md:block md:min-h-0 md:border-t md:border-hairline md:bg-panel wide:col-start-3 wide:row-start-1 wide:overflow-y-auto wide:border-t-0 wide:border-l">
          <div className="order-4 border-t border-hairline bg-panel md:order-none md:border-t-0 md:bg-transparent">
            <EffectPanel effect={layerEffect} images={state.images ?? []} scripts={state.scripts ?? []} onEditScript={setEditingScript} audio={state.audio} layerId={layer?.id} layerName={layers.length > 1 ? layer?.name : undefined} />
          </div>
          <div className={`order-2 border-t border-hairline bg-panel md:order-none md:border-t-0 md:bg-transparent ${selected ? '' : 'max-md:hidden'}`}>
            <DevicePanel device={selected} placement={selected ? placementOf(selected) : null} editing={editing} splits={state.splits ?? {}} />
          </div>
        </div>
      </main>

      <ConnectionDialog kind={dialog} onClose={() => setDialog(null)} />
      <ScriptEditor name={editingScript} onClose={() => setEditingScript(null)} onUse={runScript} />
    </div>
  );
}

/** Shown until the first state arrives, i.e. while the daemon cannot be reached. */
function Offline({ link }: { link: Link }) {
  return (
    <div className="grid min-h-dvh place-items-center p-6">
      <div className="max-w-md">
        <h1 className="flex items-center gap-2.5 text-[19px] font-semibold tracking-tight">
          <Lamp state={link === 'connecting' ? 'wait' : 'fault'} size={11} />
          OpenLumen
        </h1>
        <p className="mt-4 text-title font-medium">{link === 'connecting' ? 'Connecting…' : "Can't reach OpenLumen"}</p>
        <p className="mt-1 text-muted">
          This page is only the control panel. Start the daemon with <code className="rounded-control bg-raised px-1.5 py-0.5 text-text">openlumen</code> and keep this tab open: it connects on its own as soon as the daemon answers.
        </p>
      </div>
    </div>
  );
}
