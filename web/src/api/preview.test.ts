import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
import type { DaemonState } from './types';
import { decodePreview } from './preview';

const fixture = (name: string) => readFileSync(new URL(`./__fixtures__/${name}`, import.meta.url));
const asArrayBuffer = (b: Uint8Array): ArrayBuffer => b.buffer.slice(b.byteOffset, b.byteOffset + b.byteLength) as ArrayBuffer;

/** Builds a frame the way `crates/lumen-daemon/src/preview.rs` does. */
function encode(opts: { fpsX10?: number; us?: number; w?: number; h?: number; devices?: [string, number[]][] }): Uint8Array {
  const { fpsX10 = 600, us = 420, w = 2, h = 1, devices = [] } = opts;
  const out: number[] = [0x4c, 1];
  const u16 = (v: number) => out.push(v & 255, (v >> 8) & 255);
  u16(fpsX10);
  out.push(us & 255, (us >> 8) & 255, (us >> 16) & 255, (us >>> 24) & 255);
  u16(w);
  u16(h);
  for (let i = 0; i < w * h * 3; i++) out.push(i);
  u16(devices.length);
  for (const [id, rgb] of devices) {
    const bytes = new TextEncoder().encode(id);
    u16(bytes.length);
    out.push(...bytes);
    u16(rgb.length / 3);
    out.push(...rgb);
  }
  return Uint8Array.from(out);
}

describe('decodePreview', () => {
  it('reads a frame produced by the real daemon, and agrees with the state it came with', () => {
    const frame = decodePreview(asArrayBuffer(fixture('frame.bin')));
    expect(frame).not.toBeNull();
    const state = JSON.parse(fixture('state.json').toString()) as DaemonState;

    expect(frame!.width).toBe(80); // a quarter of the 320 x 200 canvas
    expect(frame!.height).toBe(50);
    expect(frame!.canvas.length).toBe(80 * 50 * 3);
    expect(frame!.fps).toBeGreaterThan(0);
    expect(frame!.frameMicros).toBeGreaterThanOrEqual(0);

    // Every enabled device is present, with one colour per LED.
    expect([...frame!.devices.keys()].sort()).toEqual(state.devices.filter((d) => d.enabled).map((d) => d.id).sort());
    for (const device of state.devices) {
      expect(frame!.devices.get(device.id)?.length, device.id).toBe(device.leds.length * 3);
    }
  });

  it('decodes every field of a hand-built frame', () => {
    const frame = decodePreview(asArrayBuffer(encode({ fpsX10: 595, us: 70_000, w: 2, h: 1, devices: [['rig:strip', [1, 2, 3, 4, 5, 6]], ['é', [9, 9, 9]]] })));
    expect(frame).not.toBeNull();
    expect(frame!.fps).toBe(59.5);
    expect(frame!.frameMicros).toBe(70_000);
    expect(Array.from(frame!.canvas)).toEqual([0, 1, 2, 3, 4, 5]);
    expect(Array.from(frame!.devices.get('rig:strip')!)).toEqual([1, 2, 3, 4, 5, 6]);
    expect(Array.from(frame!.devices.get('é')!)).toEqual([9, 9, 9]); // ids are UTF-8
  });

  it('accepts a frame with no devices', () => {
    expect(decodePreview(asArrayBuffer(encode({})))?.devices.size).toBe(0);
  });

  it('rejects anything that is not a whole frame of a known version', () => {
    const good = encode({ devices: [['a', [1, 2, 3]]] });
    const bad = (mutate: (b: Uint8Array) => Uint8Array) => decodePreview(asArrayBuffer(mutate(Uint8Array.from(good))));

    expect(bad((b) => ((b[0] = 0x4d), b))).toBeNull(); // wrong magic
    expect(bad((b) => ((b[1] = 2), b))).toBeNull(); // newer version
    expect(bad((b) => b.subarray(0, 11))).toBeNull(); // shorter than the header
    expect(bad((b) => b.subarray(0, b.length - 1))).toBeNull(); // cut inside the last device
    expect(bad((b) => Uint8Array.from([...b, 0]))).toBeNull(); // trailing bytes
    expect(decodePreview(asArrayBuffer(encode({ w: 0 })))).toBeNull(); // empty canvas
    expect(decodePreview(new ArrayBuffer(0))).toBeNull();
  });
});
