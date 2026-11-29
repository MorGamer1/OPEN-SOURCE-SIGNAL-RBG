// Decoder for the binary preview frames the daemon streams over the WebSocket.
//
// Layout (all integers little-endian). Keep in step with `crates/lumen-daemon/src/preview.rs`:
//
//   u8   magic = 0x4C ('L')
//   u8   version = 1
//   u16  engine frames per second x10
//   u32  average time the engine spent on a frame, microseconds
//   u16  canvas preview width
//   u16  canvas preview height
//   [w*h*3] RGB bytes, row-major
//   u16  device count
//   per device: u16 id length, id (UTF-8), u16 LED count, [LED count*3] RGB bytes
//
// LED colours are the final output (after brightness and gamma), in the order of the device's
// LED list. Devices that are switched off are not included.

export interface PreviewFrame {
  /** Engine frames per second. */
  fps: number;
  /** Average time the engine spends on one frame, in microseconds. */
  frameMicros: number;
  width: number;
  height: number;
  /** width * height * 3 bytes of RGB. */
  canvas: Uint8Array;
  /** One RGB triple per LED, keyed by device id. */
  devices: Map<string, Uint8Array>;
}

const MAGIC = 0x4c;
const VERSION = 1;

/** Returns `null` for anything that is not a well-formed frame of a known version. */
export function decodePreview(buffer: ArrayBuffer): PreviewFrame | null {
  const bytes = new Uint8Array(buffer);
  const view = new DataView(buffer);
  let at = 0;

  const have = (n: number) => at + n <= bytes.length;
  const u16 = () => {
    const v = view.getUint16(at, true);
    at += 2;
    return v;
  };

  if (!have(12) || bytes[0] !== MAGIC || bytes[1] !== VERSION) return null;
  at = 2;
  const fps = u16() / 10;
  const frameMicros = view.getUint32(at, true);
  at += 4;
  const width = u16();
  const height = u16();

  const canvasLen = width * height * 3;
  if (width === 0 || height === 0 || !have(canvasLen + 2)) return null;
  const canvas = bytes.subarray(at, at + canvasLen);
  at += canvasLen;

  const count = u16();
  const devices = new Map<string, Uint8Array>();
  const decoder = new TextDecoder();
  for (let i = 0; i < count; i++) {
    if (!have(2)) return null;
    const idLen = u16();
    if (!have(idLen + 2)) return null;
    const id = decoder.decode(bytes.subarray(at, at + idLen));
    at += idLen;
    const leds = u16();
    if (!have(leds * 3)) return null;
    devices.set(id, bytes.subarray(at, at + leds * 3));
    at += leds * 3;
  }
  if (at !== bytes.length) return null; // trailing bytes: a newer format we do not understand
  return { fps, frameMicros, width, height, canvas, devices };
}
