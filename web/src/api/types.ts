// Shapes of what the OpenLumen daemon sends. They mirror `GET /api/state` and `GET /api/effects`.

export type ParamValue = boolean | number | string;

interface SpecBase {
  /** Key used when sending a value back. */
  property: string;
  label: string;
  tooltip?: string;
}

export type ParamSpec =
  | (SpecBase & { type: 'number'; min: number; max: number; default: number })
  | (SpecBase & { type: 'hue'; min: number; max: number; default: number })
  | (SpecBase & { type: 'boolean'; default: boolean })
  | (SpecBase & { type: 'color'; default: string })
  | (SpecBase & { type: 'textfield'; default: string })
  | (SpecBase & { type: 'list'; values: string[]; default: string });

export interface EffectInfo {
  id: string;
  name: string;
  description: string;
  specs: ParamSpec[];
}

export interface EffectState extends EffectInfo {
  values: Record<string, ParamValue>;
}

/** An LED's position inside its device, in grid cells. */
export interface LedPoint {
  x: number;
  y: number;
}

/** Where a device sits on the canvas: top-left corner in canvas pixels, and pixels per grid cell. */
export interface Placement {
  x: number;
  y: number;
  scale: number;
}

export interface Device {
  id: string;
  name: string;
  vendor: string;
  kind: string;
  backend: string;
  leds: LedPoint[];
  grid: { w: number; h: number };
  placement: Placement;
  enabled: boolean;
  brightness: number;
}

export type BackendPhase = 'connecting' | 'connected' | 'error';

export interface Backend {
  id: string;
  kind: 'openrgb' | 'sim';
  state: BackendPhase;
  message: string;
  devices: number;
  address: string | null;
}

export interface DaemonState {
  version: number;
  effect: EffectState;
  brightness: number;
  gamma: number;
  fps: number;
  canvas: { width: number; height: number };
  devices: Device[];
  settings: { device_fps: number };
  backends: Backend[];
}

export interface DevicePatch {
  x?: number;
  y?: number;
  scale?: number;
  enabled?: boolean;
  brightness?: number;
}

export interface SettingsPatch {
  brightness?: number;
  gamma?: number;
  fps?: number;
  device_fps?: number;
}

export type NewBackend = { kind: 'openrgb'; id?: string; host?: string; port?: number } | { kind: 'sim'; id?: string };
