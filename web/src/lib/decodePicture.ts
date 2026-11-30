import { mergeDelays, planUpload, stripAlpha } from './pictures';

export interface DecodedPicture {
  width: number;
  height: number;
  /** `frames * width * height` pixels of 3 bytes. */
  rgb: Uint8Array;
  /** Milliseconds each frame shows. One entry for a still. */
  delays: number[];
  /** True when this browser cannot walk through a GIF's frames, so only the first was used. */
  firstFrameOnly: boolean;
}

/** Formats whose frames `ImageDecoder` can walk through. */
const ANIMATED_TYPES = ['image/gif', 'image/webp', 'image/png', 'image/apng'];
/** A GIF this long is beyond anything useful; refuse it instead of decoding for minutes. */
const MAX_SOURCE_FRAMES = 1000;
const DEFAULT_DELAY_MS = 100;

interface Surface {
  canvas: HTMLCanvasElement | OffscreenCanvas;
  ctx: CanvasRenderingContext2D | OffscreenCanvasRenderingContext2D;
}

function surface(width: number, height: number): Surface {
  const canvas = typeof OffscreenCanvas !== 'undefined' ? new OffscreenCanvas(width, height) : Object.assign(document.createElement('canvas'), { width, height });
  const ctx = canvas.getContext('2d', { willReadFrequently: true }) as Surface['ctx'] | null;
  if (!ctx) throw new Error('This browser cannot draw pictures here.');
  return { canvas, ctx };
}

/** Draws `source` scaled onto a black background and reads it back as RGB. Black first, so see-through parts go dark. */
function toRgb(s: Surface, source: CanvasImageSource, width: number, height: number): Uint8Array {
  s.ctx.fillStyle = '#000';
  s.ctx.fillRect(0, 0, width, height);
  s.ctx.imageSmoothingEnabled = true;
  s.ctx.imageSmoothingQuality = 'high';
  s.ctx.drawImage(source, 0, 0, width, height);
  return stripAlpha(s.ctx.getImageData(0, 0, width, height).data);
}

async function decodeAnimated(file: File): Promise<DecodedPicture | null> {
  if (typeof ImageDecoder === 'undefined' || !ANIMATED_TYPES.includes(file.type)) return null;
  try {
    const decoder = new ImageDecoder({ data: file.stream(), type: file.type });
    await decoder.tracks.ready;
    const frameCount = decoder.tracks.selectedTrack?.frameCount ?? 1;
    if (frameCount <= 1) {
      decoder.close();
      return null; // a still: the ordinary path handles it
    }
    if (frameCount > MAX_SOURCE_FRAMES) throw new Error(`This animation has ${frameCount} frames; the most that works is ${MAX_SOURCE_FRAMES}.`);

    const first = await decoder.decode({ frameIndex: 0 });
    const sourceW = first.image.displayWidth;
    const sourceH = first.image.displayHeight;
    first.image.close();
    const plan = planUpload(sourceW, sourceH, frameCount);
    const s = surface(plan.width, plan.height);

    const allDelays: number[] = [];
    const frames: Uint8Array[] = [];
    for (let i = 0; i < frameCount; i++) {
      const { image } = await decoder.decode({ frameIndex: i });
      allDelays.push(image.duration ? Math.round(image.duration / 1000) : DEFAULT_DELAY_MS);
      if (i % plan.keepEvery === 0) frames.push(toRgb(s, image, plan.width, plan.height));
      image.close();
    }
    decoder.close();

    const rgb = new Uint8Array(frames.length * plan.width * plan.height * 3);
    frames.forEach((frame, i) => rgb.set(frame, i * frame.length));
    return { width: plan.width, height: plan.height, rgb, delays: mergeDelays(allDelays, plan.keepEvery), firstFrameOnly: false };
  } catch (e) {
    // A too-long animation is the person's to hear about; anything else falls back to the first frame.
    if (e instanceof Error && e.message.startsWith('This animation')) throw e;
    return null;
  }
}

/**
 * Reads a picture file (PNG, JPEG, GIF, WebP, whatever this browser can show), shrinks it to what
 * the lights can use, and returns plain RGB pixels. An animated GIF or WebP keeps its frames where
 * the browser can walk through them; otherwise only the first frame is used.
 */
export async function decodePicture(file: File): Promise<DecodedPicture> {
  const animated = await decodeAnimated(file);
  if (animated) return animated;

  let bitmap: ImageBitmap;
  try {
    bitmap = await createImageBitmap(file);
  } catch {
    throw new Error(`"${file.name}" could not be read as a picture. Try a PNG, JPEG, GIF or WebP.`);
  }
  try {
    const plan = planUpload(bitmap.width, bitmap.height, 1);
    const rgb = toRgb(surface(plan.width, plan.height), bitmap, plan.width, plan.height);
    return { width: plan.width, height: plan.height, rgb, delays: [0], firstFrameOnly: typeof ImageDecoder === 'undefined' && file.type === 'image/gif' };
  } finally {
    bitmap.close();
  }
}
