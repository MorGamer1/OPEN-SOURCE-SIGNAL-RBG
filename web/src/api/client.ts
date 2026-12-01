import type { AudioSource, DaemonState, ScriptExample, ScriptReport, DevicePatch, EffectInfo, LayerPatch, LocateRun, NewBackend, ParamValue, PartConfig, SettingsPatch } from './types';

/** A request the daemon refused. `message` is the daemon's own explanation. */
export class ApiError extends Error {
  readonly status: number;
  constructor(status: number, message: string) {
    super(message);
    this.name = 'ApiError';
    this.status = status;
  }
}

async function request(method: string, path: string, body?: unknown): Promise<Response> {
  let res: Response;
  try {
    // Raw bytes (a picture's pixels) go as they are; everything else is JSON.
    const raw = body instanceof Uint8Array;
    res = await fetch(path, {
      method,
      headers: body === undefined ? undefined : { 'content-type': raw ? 'application/octet-stream' : 'application/json' },
      body: body === undefined ? undefined : raw ? new Blob([body as BlobPart]) : JSON.stringify(body),
    });
  } catch {
    throw new ApiError(0, "Can't reach the OpenLumen daemon.");
  }
  if (res.ok) return res;
  let message = `The daemon answered ${res.status}.`;
  try {
    const data: unknown = await res.json();
    if (data && typeof data === 'object' && 'error' in data && typeof data.error === 'string') message = data.error;
  } catch {
    // Not JSON; keep the generic message.
  }
  throw new ApiError(res.status, message);
}

async function send(method: string, path: string, body?: unknown): Promise<void> {
  await request(method, path, body);
}

async function read<T>(path: string): Promise<T> {
  const res = await request('GET', path);
  return (await res.json()) as T;
}

function layerQuery(layer: number | undefined): string {
  return layer === undefined ? '' : `?layer=${layer}`;
}

export const api = {
  state: () => read<DaemonState>('/api/state'),
  effects: () => read<EffectInfo[]>('/api/effects'),
  /** Switches the effect of a layer (the bottom one if none is named). Without `params` it starts from its defaults. */
  setEffect: (id: string, params?: Record<string, ParamValue>, layer?: number) => send('PUT', `/api/effect${layerQuery(layer)}`, { id, params }),
  setParams: (params: Record<string, ParamValue>, layer?: number) => send('PATCH', `/api/effect/params${layerQuery(layer)}`, params),
  /** Adds a layer on top and returns its id. */
  addLayer: async (effect = 'solid') => {
    const res = await request('POST', '/api/layers', { effect });
    return ((await res.json()) as { id: number }).id;
  },
  patchLayer: (id: number, patch: LayerPatch) => send('PATCH', `/api/layers/${id}`, patch),
  deleteLayer: (id: number) => send('DELETE', `/api/layers/${id}`),
  /** Moves a layer to a place in the stack (0 is the bottom). */
  moveLayer: (id: number, to: number) => send('POST', `/api/layers/${id}/move`, { to }),
  setSettings: (patch: SettingsPatch) => send('PATCH', '/api/settings', patch),
  patchDevice: (id: string, patch: DevicePatch) => send('PATCH', `/api/devices/${encodeURIComponent(id)}`, patch),
  /** Splits a device into parts. An empty list shows it as one device again. */
  putSplits: (deviceId: string, parts: PartConfig[]) => send('PUT', `/api/splits/${encodeURIComponent(deviceId)}`, { parts }),
  /** Lights a run of the device's LEDs and turns the rest of it off for a few seconds. */
  locate: (deviceId: string, run: LocateRun) => send('POST', `/api/locate/${encodeURIComponent(deviceId)}`, run),
  /** Gives the device back to the effect. */
  stopLocate: (deviceId: string) => send('DELETE', `/api/locate/${encodeURIComponent(deviceId)}`),
  /**
   * Keeps a picture under a name (replacing one with that name). `rgb` is the pixels, 3 bytes each,
   * frame after frame; `delays` has one number of milliseconds per frame.
   */
  putImage: (name: string, size: { width: number; height: number; delays: number[] }, rgb: Uint8Array) => {
    const query = new URLSearchParams({ width: String(size.width), height: String(size.height) });
    if (size.delays.length > 1) query.set('delays', size.delays.join(','));
    return send('PUT', `/api/images/${encodeURIComponent(name)}?${query}`, rgb);
  },
  /** Chooses what the sound effects listen to. */
  setAudioSource: (source: AudioSource) => send('PUT', '/api/audio', { source }),
  /** The source of a script. */
  getScript: async (name: string) => {
    const res = await request('GET', `/api/scripts/${encodeURIComponent(name)}`);
    return (await res.json()) as { name: string; source: string };
  },
  /** Saves a script (a script that is wrong is saved too) and says what is wrong with it. */
  putScript: async (name: string, source: string) => {
    const res = await request('PUT', `/api/scripts/${encodeURIComponent(name)}`, { source });
    return (await res.json()) as ScriptReport;
  },
  deleteScript: (name: string) => send('DELETE', `/api/scripts/${encodeURIComponent(name)}`),
  /** Checks a script without saving it. */
  checkScript: async (source: string) => {
    const res = await request('POST', '/api/script-check', { source });
    return (await res.json()) as ScriptReport;
  },
  scriptExamples: () => read<ScriptExample[]>('/api/script-examples'),
  deleteImage: (name: string) => send('DELETE', `/api/images/${encodeURIComponent(name)}`),
  resetLayout: () => send('POST', '/api/layout/reset'),
  /** Saves the current look under a name (replacing one with that name). */
  savePreset: (name: string) => send('PUT', `/api/presets/${encodeURIComponent(name)}`),
  applyPreset: (name: string) => send('POST', `/api/presets/${encodeURIComponent(name)}/apply`),
  deletePreset: (name: string) => send('DELETE', `/api/presets/${encodeURIComponent(name)}`),
  /** Saves where the devices sit now, and how they are split. */
  saveLayout: (name: string) => send('PUT', `/api/layouts/${encodeURIComponent(name)}`),
  applyLayout: (name: string) => send('POST', `/api/layouts/${encodeURIComponent(name)}/apply`),
  deleteLayout: (name: string) => send('DELETE', `/api/layouts/${encodeURIComponent(name)}`),
  addBackend: (backend: NewBackend) => send('POST', '/api/backends', backend),
  removeBackend: (id: string) => send('DELETE', `/api/backends/${encodeURIComponent(id)}`),
};

/** Address of the live socket, on the same host that served this page. */
export function socketUrl(): string {
  const scheme = location.protocol === 'https:' ? 'wss' : 'ws';
  return `${scheme}://${location.host}/ws`;
}
