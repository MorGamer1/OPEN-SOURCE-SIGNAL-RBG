import { describe, expect, it } from 'vitest';
import type { Placement } from '../api/types';
import {
  MAX_SCALE,
  MIN_SCALE,
  clampPlacement,
  deviceRect,
  dragMove,
  dragScale,
  fitPlot,
  hitTest,
  ledPosition,
  samePlacement,
  scaleToSlider,
  sliderToScale,
  toPx,
  toUnits,
} from './geometry';

const margins = { left: 30, top: 20, right: 10, bottom: 10 };
const canvas = { width: 320, height: 200 };

describe('LED positions', () => {
  it('sit at the centre of their cell, like the daemon samples them', () => {
    // Same numbers as the Rust tests in `lumen-core::layout`.
    expect(ledPosition({ x: 1, y: 1 }, { x: 0, y: 0, scale: 2 })).toEqual({ x: 3, y: 3 });
    expect(ledPosition({ x: 0, y: 0 }, { x: 1, y: 2, scale: 2 })).toEqual({ x: 2, y: 3 });
  });

  it('device footprint is the grid times the scale', () => {
    expect(deviceRect({ w: 18, h: 6 }, { x: 196, y: 4, scale: 5 })).toEqual({ x: 196, y: 4, w: 90, h: 30 });
  });
});

describe('fitting the plot', () => {
  it('uses the full width when height is not a limit', () => {
    const fit = fitPlot(830, null, canvas, margins);
    expect(fit.view.width).toBe(790);
    expect(fit.view.height).toBe(494); // 790 / 1.6, rounded
    expect(fit.width).toBe(830);
    expect(fit.height).toBe(494 + 30);
    expect(fit.view.pxPerUnit).toBeCloseTo(790 / 320);
  });

  it('shrinks to fit a short window and keeps the aspect ratio', () => {
    const fit = fitPlot(1400, 400, canvas, margins);
    expect(fit.height).toBeLessThanOrEqual(400);
    expect(fit.view.width / fit.view.height).toBeCloseTo(1.6, 1);
  });

  it('never collapses to nothing', () => {
    expect(fitPlot(20, 10, canvas, margins).view.width).toBeGreaterThanOrEqual(120);
  });

  it('converts between canvas units and pixels both ways', () => {
    const { view } = fitPlot(830, null, canvas, margins);
    const px = toPx(view, { x: 100, y: 50 });
    expect(px.x).toBeCloseTo(30 + 100 * view.pxPerUnit);
    const back = toUnits(view, px);
    expect(back.x).toBeCloseTo(100);
    expect(back.y).toBeCloseTo(50);
  });
});

describe('hit testing', () => {
  const { view } = fitPlot(830, null, canvas, margins);
  const at = (x: number, y: number) => toPx(view, { x, y });
  const keyboard = { id: 'kb', grid: { w: 18, h: 6 }, placement: { x: 100, y: 50, scale: 5 }, enabled: true };
  const fan = { id: 'fan', grid: { w: 6, h: 6 }, placement: { x: 150, y: 60, scale: 5 }, enabled: true }; // overlaps the keyboard
  const devices = [keyboard, fan];

  it('finds a device and returns null on empty canvas', () => {
    expect(hitTest(devices, view, at(110, 60), null)).toEqual({ id: 'kb', part: 'body' });
    expect(hitTest(devices, view, at(5, 5), null)).toBeNull();
  });

  it('prefers the device drawn last where they overlap', () => {
    expect(hitTest(devices, view, at(160, 70), null)).toEqual({ id: 'fan', part: 'body' });
  });

  it('gives the selected device its scale handle at the bottom-right corner', () => {
    const corner = at(100 + 90, 50 + 30);
    expect(hitTest(devices, view, corner, 'kb')).toEqual({ id: 'kb', part: 'handle' });
    expect(hitTest(devices, view, corner, null)).toEqual({ id: 'kb', part: 'body' });
  });

  it('lets disabled devices be selected, but live ones win', () => {
    const off = { ...keyboard, enabled: false };
    expect(hitTest([off], view, at(110, 60), null)).toEqual({ id: 'kb', part: 'body' });
    expect(hitTest([off, fan], view, at(160, 70), null)).toEqual({ id: 'fan', part: 'body' });
    expect(hitTest([off, { ...fan, placement: { x: 0, y: 0, scale: 5 } }], view, at(110, 60), null)).toEqual({ id: 'kb', part: 'body' });
  });

  it('keeps tiny devices easy to grab', () => {
    const dot = { id: 'dot', grid: { w: 1, h: 1 }, placement: { x: 200, y: 100, scale: 0.25 }, enabled: true };
    const p = at(200, 100);
    expect(hitTest([dot], view, { x: p.x + 6, y: p.y + 6 }, null)).toEqual({ id: 'dot', part: 'body' });
  });
});

describe('dragging', () => {
  const start: Placement = { x: 100, y: 50, scale: 5 };

  it('moves by the pointer delta in whole canvas pixels', () => {
    expect(dragMove(start, { x: 10, y: 10 }, { x: 25.4, y: 7.6 }, false)).toEqual({ x: 115, y: 48, scale: 5 });
  });

  it('snaps to a 5 pixel grid on request', () => {
    expect(dragMove(start, { x: 0, y: 0 }, { x: 12, y: -8 }, true)).toEqual({ x: 110, y: 40, scale: 5 });
  });

  it('cannot be dragged out of the range the daemon accepts', () => {
    expect(dragMove(start, { x: 0, y: 0 }, { x: 99999, y: -99999 }, false)).toMatchObject({ x: 1000, y: -1000 });
  });

  it('scales a square device by the corner', () => {
    // 6 x 6 grid at scale 5 is 30 px wide; dragging the corner out to 60 px wide gives scale 10.
    const fan: Placement = { x: 10, y: 10, scale: 5 };
    expect(dragScale({ w: 6, h: 6 }, fan, { x: 70, y: 70 }, false).scale).toBeCloseTo(10, 5);
    expect(dragScale({ w: 6, h: 6 }, fan, { x: 70, y: 70 }, false)).toMatchObject({ x: 10, y: 10 }); // top-left stays
  });

  it('scales a long strip by its length, whatever the pointer does vertically', () => {
    const strip: Placement = { x: 0, y: 0, scale: 1.5 };
    const a = dragScale({ w: 60, h: 1 }, strip, { x: 120, y: 0 }, false).scale;
    const b = dragScale({ w: 60, h: 1 }, strip, { x: 120, y: 40 }, false).scale;
    expect(a).toBeCloseTo(2, 1);
    expect(Math.abs(a - b)).toBeLessThan(0.7);
  });

  it('stays inside the allowed scale range', () => {
    const fan: Placement = { x: 10, y: 10, scale: 5 };
    expect(dragScale({ w: 6, h: 6 }, fan, { x: 10, y: 10 }, false).scale).toBe(MIN_SCALE);
    expect(dragScale({ w: 6, h: 6 }, fan, { x: 9999, y: 9999 }, false).scale).toBe(MAX_SCALE);
    expect(dragScale({ w: 6, h: 6 }, fan, { x: -50, y: -50 }, true).scale).toBe(MIN_SCALE);
  });
});

describe('numbers', () => {
  it('clamps like the daemon and survives NaN', () => {
    expect(clampPlacement({ x: NaN, y: 5000, scale: 1e9 })).toEqual({ x: 0, y: 1000, scale: MAX_SCALE });
    expect(clampPlacement({ x: 1, y: 1, scale: 0 }).scale).toBe(MIN_SCALE);
  });

  it('size slider is logarithmic and round-trips', () => {
    expect(sliderToScale(0)).toBe(MIN_SCALE);
    expect(sliderToScale(1)).toBe(MAX_SCALE);
    for (const scale of [0.5, 1.5, 5, 15, 40]) {
      expect(sliderToScale(scaleToSlider(scale))).toBeCloseTo(scale, 1);
    }
    // The useful range (strips to fans) is not squeezed into one end of the slider.
    expect(scaleToSlider(1.5)).toBeGreaterThan(0.25);
    expect(scaleToSlider(15)).toBeLessThan(0.8);
  });

  it('compares placements with a little tolerance', () => {
    expect(samePlacement({ x: 1, y: 2, scale: 3 }, { x: 1.004, y: 2, scale: 3 })).toBe(true);
    expect(samePlacement({ x: 1, y: 2, scale: 3 }, { x: 1.5, y: 2, scale: 3 })).toBe(false);
  });
});
