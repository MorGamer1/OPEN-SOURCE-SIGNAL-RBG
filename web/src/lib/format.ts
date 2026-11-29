import type { Backend } from '../api/types';

const KINDS: Record<string, string> = {
  motherboard: 'Motherboard',
  dram: 'Memory',
  gpu: 'Graphics card',
  cooler: 'Cooler',
  ledstrip: 'LED strip',
  keyboard: 'Keyboard',
  mouse: 'Mouse',
  mousemat: 'Mouse mat',
  headset: 'Headset',
  headset_stand: 'Headset stand',
  gamepad: 'Gamepad',
  light: 'Light',
  speaker: 'Speaker',
  virtual: 'Virtual device',
  storage: 'Storage',
  case: 'Case',
  microphone: 'Microphone',
  accessory: 'Accessory',
  keypad: 'Keypad',
  unknown: 'Device',
};

export function kindLabel(kind: string): string {
  const known = KINDS[kind];
  if (known) return known;
  const spaced = kind.replace(/[_-]+/g, ' ').trim();
  return spaced ? spaced[0]!.toUpperCase() + spaced.slice(1) : 'Device';
}

export function plural(n: number, one: string, many = `${one}s`): string {
  return `${n} ${n === 1 ? one : many}`;
}

/** Fixed decimals, but never "-0". */
export function fixed(value: number, decimals: number): string {
  const text = value.toFixed(decimals);
  return /^-0(\.0+)?$/.test(text) ? text.slice(1) : text;
}

export interface BackendNote {
  /** One line, plain words. */
  headline: string;
  /** What to do about it, if anything. */
  hint?: string;
  tone: 'ok' | 'wait' | 'fault';
}

/** Says what a connection's state means for the person using it. */
export function describeBackend(b: Backend): BackendNote {
  switch (b.state) {
    case 'connected':
      return { headline: b.kind === 'sim' ? 'Virtual devices' : 'Connected', hint: b.kind === 'sim' ? undefined : b.message, tone: 'ok' };
    case 'connecting':
      return { headline: 'Connecting', tone: 'wait' };
    case 'error': {
      if (/refused/i.test(b.message)) {
        return {
          headline: "OpenRGB isn't answering",
          hint: `Start OpenRGB and switch on its SDK Server. Nothing is listening at ${b.address ?? 'that address'} yet; this connection keeps retrying.`,
          tone: 'fault',
        };
      }
      // Drop the daemon's retry countdown: it is only accurate at the moment it was written.
      return { headline: b.message.replace(/;?\s*retrying in \d+s\s*$/i, '') || 'Connection failed', tone: 'fault' };
    }
  }
}

/** Valid ids for a new connection, same rule as the daemon. */
export const BACKEND_ID = /^[a-z0-9][a-z0-9_-]{0,31}$/;
