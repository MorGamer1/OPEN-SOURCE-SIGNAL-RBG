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
  | (SpecBase & { type: 'list'; values: string[]; default: string })
  /** The name of an uploaded picture; the UI offers the pictures that exist. */
  | (SpecBase & { type: 'image'; default: string })
  /** The name of a script someone wrote; the UI offers the scripts that exist. */
  | (SpecBase & { type: 'script'; default: string });

export interface EffectInfo {
  id: string;
  name: string;
  description: string;
  /** Whether it follows the sound playing on the computer. */
  audio?: boolean;
  specs: ParamSpec[];
}

export interface EffectState extends EffectInfo {
  values: Record<string, ParamValue>;
}

/** A script someone wrote, as the list shows it. */
export interface ScriptInfo {
  name: string;
  /** What is wrong with it right now, in words, or null. */
  problem: string | null;
  /** How it draws: `draw` paints shapes once a frame, `pixel` gives each LED its colour. Null if it does not compile. */
  mode: 'draw' | 'pixel' | null;
  /** Whether it reads the sound. */
  sound: boolean;
}

/** What checking a script found. */
export interface ScriptReport {
  ok: boolean;
  error: { message: string; line: number | null; column: number | null } | null;
  mode: 'draw' | 'pixel' | null;
  sound: boolean;
  /** The settings it declares. */
  params: ParamSpec[];
  /** Lines of `// @param` that could not be used, in words. */
  param_problems: string[];
}

export interface ScriptExample {
  name: string;
  description: string;
  source: string;
}

/** What the sound effects listen to: the sound playing on the computer, or a made-up demo. */
export type AudioSource = 'system' | 'demo';

export interface AudioStatus {
  source: AudioSource;
  /** Whether this build can listen to that source at all. */
  available: boolean;
  /** Whether it is listening right now. */
  active: boolean;
  /** What it is listening to, once it is. */
  device: string | null;
  /** Why it is not working, in words. */
  message: string | null;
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

export type PartShape = 'strip' | 'ring';

/** A named run of LEDs inside one device, placed on the canvas on its own. */
export interface PartConfig {
  name: string;
  /** First LED of the part, counted from 0 in the order the device lists its LEDs. */
  first: number;
  count: number;
  shape: PartShape;
  /** Rings only: which LED of the part (from 0, along the chain) is at the top. Left out when 0. */
  top?: number;
  /** Rings only: the chain runs counter-clockwise from the top. Left out when false. */
  reverse?: boolean;
}

/** How to light a run of LEDs to find them: all white, or red, green, blue along the chain. */
export type LocateMode = 'range' | 'direction';

export interface LocateRun {
  /** First LED of the run, counted from 0 along the whole device. */
  first: number;
  count: number;
  mode?: LocateMode;
  /** How long it stays lit if nobody asks again. */
  seconds?: number;
}

/** A zone of a device (a lighting header, a keyboard matrix, ...): a run of its LEDs. */
export interface ZoneRef {
  name: string;
  /** First LED of the zone, counted from 0. */
  first: number;
  count: number;
}

/** The whole device a part (or an unsplit device) belongs to. */
export interface ControllerRef {
  id: string;
  name: string;
  /** LEDs in the whole device. */
  leds: number;
  /** Its zones that have LEDs. */
  zones: ZoneRef[];
}

export interface Device {
  id: string;
  name: string;
  vendor: string;
  kind: string;
  backend: string;
  /** Set when the device can be split into parts; virtual devices have none. */
  controller?: ControllerRef | null;
  leds: LedPoint[];
  grid: { w: number; h: number };
  placement: Placement;
  enabled: boolean;
  brightness: number;
}

export type BackendPhase = 'connecting' | 'connected' | 'error';

export interface Backend {
  id: string;
  kind: 'openrgb' | 'govee' | 'sim';
  state: BackendPhase;
  message: string;
  devices: number;
  address: string | null;
}

/** How a layer's colours are laid over the layers below it. */
export type BlendMode = 'normal' | 'add' | 'multiply' | 'screen';

/** One effect laid over the layers below it. */
export interface LayerState {
  id: number;
  name: string;
  enabled: boolean;
  blend: BlendMode;
  /** 0 to 1. */
  opacity: number;
  /** The devices (or parts) it is aimed at. Empty means every device. */
  targets: string[];
  effect: EffectState;
}

export interface LayerPatch {
  name?: string;
  enabled?: boolean;
  blend?: BlendMode;
  opacity?: number;
  targets?: string[];
}

export interface DaemonState {
  version: number;
  /** The bottom layer's effect. */
  effect: EffectState;
  /** All the layers, bottom first. */
  layers: LayerState[];
  brightness: number;
  gamma: number;
  fps: number;
  canvas: { width: number; height: number };
  devices: Device[];
  settings: { device_fps: number };
  backends: Backend[];
  /** Devices split into parts, by the id of the device that is split. */
  splits: Record<string, PartConfig[]>;
  presets: PresetInfo[];
  /** Pictures the picture effect can show. */
  images: ImageInfo[];
  /** Listening to the sound playing on the computer. */
  audio?: AudioStatus;
  /** The scripts people wrote, and what is wrong with them. */
  scripts?: ScriptInfo[];
  layouts: LayoutInfo[];
}

/** A picture the daemon keeps for the picture effect. */
export interface ImageInfo {
  name: string;
  width: number;
  height: number;
  /** More than 1 for an animated picture. */
  frames: number;
  /** Memory the pixels take. */
  bytes: number;
}

/** A saved look: an effect with its settings, and the master brightness and gamma. */
export interface PresetInfo {
  name: string;
  /** Id of the effect of its bottom layer. */
  effect: string;
  /** How many layers it has. */
  layers: number;
  brightness: number;
  gamma: number;
}

/** A saved arrangement of the devices on the canvas. */
export interface LayoutInfo {
  name: string;
  devices: number;
  parts: number;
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

export type NewBackend =
  | { kind: 'openrgb'; id?: string; host?: string; port?: number }
  | { kind: 'govee'; id?: string; addresses?: string[] }
  | { kind: 'sim'; id?: string };
