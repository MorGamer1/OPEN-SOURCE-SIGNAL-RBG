/**
 * Preparing a picture for the daemon. The daemon takes plain RGB pixels (it knows no image
 * formats), so the browser decodes the picture, shrinks it and sends the pixels. The limits here
 * keep an upload well inside the daemon's own (24 MB for one picture).
 */

/** The most one upload may carry, in bytes of RGB. The daemon refuses more than 24 MB. */
export const MAX_UPLOAD_BYTES = 20 * 1024 * 1024;
/** More frames than this are thinned out: an animation this long looks the same at 120. */
export const MAX_UPLOAD_FRAMES = 120;
/** The canvas is 320 x 200, so a still never needs more than this on its longest side, even zoomed in. */
const MAX_SIDE_STILL = 800;
const MAX_SIDE_ANIMATED = 480;
export const MAX_NAME_CHARS = 40;

export interface UploadPlan {
  width: number;
  height: number;
  /** Keep every n-th frame (1 keeps all of them). */
  keepEvery: number;
  /** Frames that will be sent. */
  frames: number;
}

/**
 * How big to make a `width` x `height` picture of `frames` frames, and how many of its frames to
 * keep: never bigger than it is, never past the side limit, and never more bytes than one upload
 * may carry.
 */
export function planUpload(width: number, height: number, frames: number): UploadPlan {
  const total = Math.max(1, Math.floor(frames));
  const keepEvery = Math.max(1, Math.ceil(total / MAX_UPLOAD_FRAMES));
  const kept = Math.ceil(total / keepEvery);
  const longest = Math.max(width, height, 1);
  let scale = Math.min(1, (kept > 1 ? MAX_SIDE_ANIMATED : MAX_SIDE_STILL) / longest);
  const bytesAt = (s: number) => Math.max(1, Math.round(width * s)) * Math.max(1, Math.round(height * s)) * 3 * kept;
  if (bytesAt(scale) > MAX_UPLOAD_BYTES) scale *= Math.sqrt(MAX_UPLOAD_BYTES / bytesAt(scale)) * 0.98;
  return { width: Math.max(1, Math.round(width * scale)), height: Math.max(1, Math.round(height * scale)), keepEvery, frames: kept };
}

/**
 * The delays of the frames that are kept, in milliseconds. When frames are thinned out, each kept
 * frame also stands for the ones left out after it, so the animation lasts as long as before.
 */
export function mergeDelays(delays: readonly number[], keepEvery: number): number[] {
  const out: number[] = [];
  for (let i = 0; i < delays.length; i += keepEvery) {
    let sum = 0;
    for (let j = i; j < Math.min(i + keepEvery, delays.length); j++) sum += delays[j]!;
    out.push(sum);
  }
  return out;
}

/** Drops the alpha channel of RGBA pixels. Draw on a black background first, and it is all 255. */
export function stripAlpha(rgba: ArrayLike<number>): Uint8Array {
  const pixels = Math.floor(rgba.length / 4);
  const out = new Uint8Array(pixels * 3);
  for (let i = 0; i < pixels; i++) {
    out[i * 3] = rgba[i * 4]!;
    out[i * 3 + 1] = rgba[i * 4 + 1]!;
    out[i * 3 + 2] = rgba[i * 4 + 2]!;
  }
  return out;
}

/** A picture's name from its file name: no extension, tidy spaces, at most 40 characters. */
export function nameFromFile(fileName: string): string {
  const base = fileName.replace(/\.[^.]*$/, '').replace(/[\s_]+/g, ' ').replace(/\p{Cc}/gu, '').trim();
  const name = Array.from(base).slice(0, MAX_NAME_CHARS).join('').trim();
  return name === '' ? 'Picture' : name;
}

/** `name`, or `name 2`, `name 3`... if it is taken, so uploading never replaces a picture by accident. */
export function uniqueName(name: string, taken: readonly string[]): string {
  const used = new Set(taken);
  if (!used.has(name)) return name;
  for (let n = 2; ; n++) {
    const suffix = ` ${n}`;
    const candidate = Array.from(name).slice(0, MAX_NAME_CHARS - suffix.length).join('').trim() + suffix;
    if (!used.has(candidate)) return candidate;
  }
}

export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(0)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}
