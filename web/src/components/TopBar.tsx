import { api } from '../api/client';
import type { DaemonState } from '../api/types';
import { fixed } from '../lib/format';
import { describeError, useToast } from '../state/toasts';
import type { Link } from '../state/useDaemon';
import { useHeldValue } from '../state/useHeldValue';
import { useThrottled } from '../state/useThrottled';
import { Fader, Field, GearIcon, Lamp } from './ui';

const ENGINE_RATES = [30, 60, 90, 120, 144];
const DEVICE_RATES = [10, 20, 30, 45, 60];

function withCurrent(options: number[], current: number): number[] {
  return options.includes(current) ? options : [...options, current].sort((a, b) => a - b);
}

export function TopBar({ state, link }: { state: DaemonState | null; link: Link }) {
  const toast = useToast();
  const sendBrightness = useThrottled((brightness: number) => {
    api.setSettings({ brightness }).catch((e: unknown) => toast(describeError(e)));
  }, 60);
  const sendGamma = useThrottled((gamma: number) => {
    api.setSettings({ gamma }).catch((e: unknown) => toast(describeError(e)));
  }, 60);

  const [brightness, setBrightness] = useHeldValue(state?.brightness ?? 1);
  const [gamma, setGamma] = useHeldValue(state?.gamma ?? 1);

  const patch = (settings: Parameters<typeof api.setSettings>[0]) => {
    api.setSettings(settings).catch((e: unknown) => toast(describeError(e)));
  };

  return (
    <header className="flex min-h-[52px] flex-wrap items-center gap-x-5 gap-y-2 border-b border-hairline bg-panel px-4 py-2">
      <h1 className="flex items-center gap-2.5 text-[19px] leading-6 font-semibold tracking-tight">
        <Lamp state={link === 'open' ? 'lit' : link === 'connecting' ? 'wait' : 'fault'} size={11} />
        OpenLumen
      </h1>

      <div className="ml-auto flex items-center gap-5">
        {link !== 'open' && (
          <p className="text-muted" role="status">
            {link === 'connecting' ? 'Connecting…' : 'Connection lost, retrying'}
          </p>
        )}
        {state && (
          <>
            <div className="w-36 sm:w-64">
              <Fader
                label="Brightness"
                value={Math.round(brightness * 100)}
                min={0}
                max={100}
                step={1}
                display={`${Math.round(brightness * 100)}%`}
                hint="Master brightness for every device"
                onChange={(v) => {
                  setBrightness(v / 100);
                  sendBrightness.call(v / 100);
                }}
              />
            </div>
            <button type="button" className="btn btn-quiet" popoverTarget="engine-settings" aria-label="Engine settings" title="Engine settings">
              <GearIcon />
            </button>
          </>
        )}
      </div>

      {state && (
        <div id="engine-settings" popover="auto" className="sheet">
          <div className="grid gap-4 p-4">
            <h2 className="text-title font-semibold">Engine</h2>
            <Fader
              label="Gamma"
              value={gamma}
              min={0.5}
              max={3}
              step={0.05}
              display={fixed(gamma, 2)}
              hint="Higher values darken the mid-tones so fades look even on LEDs. 1.00 leaves colours untouched."
              onChange={(v) => {
                setGamma(v);
                sendGamma.call(v);
              }}
            />
            <Field label="Effect frame rate">
              {(id) => (
                <select id={id} className="field" value={state.fps} onChange={(e) => patch({ fps: Number(e.currentTarget.value) })}>
                  {withCurrent(ENGINE_RATES, state.fps).map((n) => (
                    <option key={n} value={n}>
                      {n} fps
                    </option>
                  ))}
                </select>
              )}
            </Field>
            <Field label="Device update rate">
              {(id) => (
                <select
                  id={id}
                  className="field"
                  value={state.settings.device_fps}
                  onChange={(e) => patch({ device_fps: Number(e.currentTarget.value) })}
                >
                  {withCurrent(DEVICE_RATES, state.settings.device_fps).map((n) => (
                    <option key={n} value={n}>
                      {n} updates per second
                    </option>
                  ))}
                </select>
              )}
            </Field>
            <p className="text-meta text-muted">Lower the update rate if a controller flickers or lags: each device is sent colours that often, at most.</p>
            <button
              type="button"
              className="btn"
              onClick={() => {
                api.resetLayout().catch((e: unknown) => toast(describeError(e)));
              }}
            >
              Reset layout
            </button>
          </div>
        </div>
      )}
    </header>
  );
}
