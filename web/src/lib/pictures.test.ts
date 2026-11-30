import { describe, expect, it } from 'vitest';
import { MAX_UPLOAD_BYTES, MAX_UPLOAD_FRAMES, formatBytes, mergeDelays, nameFromFile, planUpload, stripAlpha, uniqueName } from './pictures';

describe('planUpload', () => {
  it('never makes a picture bigger', () => {
    expect(planUpload(200, 100, 1)).toEqual({ width: 200, height: 100, keepEvery: 1, frames: 1 });
  });

  it('shrinks a big still to 800 on its longest side, keeping its shape', () => {
    expect(planUpload(4000, 2000, 1)).toEqual({ width: 800, height: 400, keepEvery: 1, frames: 1 });
    expect(planUpload(1000, 4000, 1)).toEqual({ width: 200, height: 800, keepEvery: 1, frames: 1 });
  });

  it('shrinks an animation more, to 480', () => {
    expect(planUpload(960, 480, 10)).toEqual({ width: 480, height: 240, keepEvery: 1, frames: 10 });
  });

  it('thins out a very long animation to at most 120 frames', () => {
    const plan = planUpload(100, 100, 500);
    expect(plan.keepEvery).toBe(5);
    expect(plan.frames).toBe(100);
    expect(planUpload(100, 100, 121).frames).toBeLessThanOrEqual(MAX_UPLOAD_FRAMES);
    expect(planUpload(100, 100, 120)).toMatchObject({ keepEvery: 1, frames: 120 });
  });

  it('keeps every upload under the byte limit, whatever the picture', () => {
    for (const [w, h, f] of [
      [4000, 4000, 1],
      [2000, 1000, 120],
      [480, 480, 120],
      [3000, 3000, 400],
      [1, 5000, 1],
      [5000, 1, 300],
    ] as const) {
      const p = planUpload(w, h, f);
      expect(p.width * p.height * 3 * p.frames, `${w}x${h}x${f}`).toBeLessThanOrEqual(MAX_UPLOAD_BYTES);
      expect(p.width).toBeGreaterThanOrEqual(1);
      expect(p.height).toBeGreaterThanOrEqual(1);
    }
  });

  it('copes with nonsense without breaking', () => {
    expect(planUpload(0, 0, 0)).toMatchObject({ width: 1, height: 1, frames: 1 });
  });
});

describe('mergeDelays', () => {
  it('keeps the delays when every frame is kept', () => {
    expect(mergeDelays([100, 50, 70], 1)).toEqual([100, 50, 70]);
  });

  it('adds the delays of the frames left out to the one kept, so the animation lasts as long', () => {
    const merged = mergeDelays([10, 20, 30, 40, 50], 2);
    expect(merged).toEqual([30, 70, 50]);
    expect(merged.reduce((a, b) => a + b, 0)).toBe(150);
  });

  it('gives exactly as many delays as the plan keeps frames', () => {
    for (const frames of [1, 7, 120, 121, 500, 999]) {
      const plan = planUpload(100, 100, frames);
      expect(mergeDelays(new Array<number>(frames).fill(40), plan.keepEvery).length, `${frames} frames`).toBe(plan.frames);
    }
  });
});

describe('stripAlpha', () => {
  it('turns RGBA into RGB', () => {
    expect([...stripAlpha([1, 2, 3, 255, 4, 5, 6, 255])]).toEqual([1, 2, 3, 4, 5, 6]);
    expect(stripAlpha([]).length).toBe(0);
    expect(stripAlpha([1, 2, 3]).length).toBe(0); // a partial pixel is dropped
  });
});

describe('names', () => {
  it('makes a name from a file name', () => {
    expect(nameFromFile('sunset_over  the-sea.PNG')).toBe('sunset over the-sea');
    expect(nameFromFile('.gif')).toBe('Picture');
    expect(nameFromFile('')).toBe('Picture');
    expect(nameFromFile('no extension')).toBe('no extension');
    expect(nameFromFile('a.b.c.jpg')).toBe('a.b.c');
    expect(Array.from(nameFromFile('x'.repeat(100) + '.png')).length).toBe(40);
    expect(nameFromFile('line\nbreak.png')).toBe('line break');
  });

  it('adds a number when the name is taken, and stays within 40 characters', () => {
    expect(uniqueName('Sky', [])).toBe('Sky');
    expect(uniqueName('Sky', ['Sky'])).toBe('Sky 2');
    expect(uniqueName('Sky', ['Sky', 'Sky 2', 'Sky 3'])).toBe('Sky 4');
    const long = 'y'.repeat(40);
    const next = uniqueName(long, [long]);
    expect(Array.from(next).length).toBeLessThanOrEqual(40);
    expect(next.endsWith(' 2')).toBe(true);
  });
});

describe('formatBytes', () => {
  it('reads like a person would say it', () => {
    expect(formatBytes(12)).toBe('12 B');
    expect(formatBytes(2048)).toBe('2 KB');
    expect(formatBytes(5 * 1024 * 1024 + 300 * 1024)).toBe('5.3 MB');
  });
});
