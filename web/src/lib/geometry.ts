// Placement maths for the light plot. Everything here is pure so it can be tested without a browser.
//
// Two coordinate systems meet in the plot:
//   canvas units  the effect canvas (320 x 200 by default); devices are placed in these
//   css pixels    where things are drawn inside the plot's <canvas> element
// A device's LED sits at the centre of its grid cell, exactly where the daemon samples it:
//   canvas x = placement.x + (led.x + 0.5) * placement.scale

import type { Device, LedPoint, Placement } from '../api/types';

// Same limits as the daemon (`lumen-core::layout::Placement::clamped`).
export const MIN_SCALE = 0.25;
export const MAX_SCALE = 60;
export const COORD_LIMIT = 1000;

export interface Point {
  x: number;
  y: number;
}

export interface Rect {
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface Margins {
  left: number;
  top: number;
  right: number;
  bottom: number;
}

/** Maps canvas units to css pixels inside the plot element. */
export interface PlotView {
  /** Top-left of the plot rectangle, css px. */
  left: number;
  top: number;
  /** Size of the plot rectangle, css px. */
  width: number;
  height: number;
  /** Css px per canvas unit. */
  pxPerUnit: number;
}

const finite = (v: number, fallback: number) => (Number.isFinite(v) ? v : fallback);
const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v));

export function clampPlacement(p: Placement): Placement {
  return {
    x: clamp(finite(p.x, 0), -COORD_LIMIT, COORD_LIMIT),
    y: clamp(finite(p.y, 0), -COORD_LIMIT, COORD_LIMIT),
    scale: clamp(finite(p.scale, 1), MIN_SCALE, MAX_SCALE),
  };
}

export function snapTo(value: number, step: number): number {
  return Math.round(value / step) * step;
}

/** Footprint of a device on the canvas, in canvas units. */
export function deviceRect(grid: Device['grid'], p: Placement): Rect {
  return { x: p.x, y: p.y, w: grid.w * p.scale, h: grid.h * p.scale };
}

/** Where an LED sits on the canvas, in canvas units. */
export function ledPosition(led: LedPoint, p: Placement): Point {
  return { x: p.x + (led.x + 0.5) * p.scale, y: p.y + (led.y + 0.5) * p.scale };
}

export function toPx(view: PlotView, u: Point): Point {
  return { x: view.left + u.x * view.pxPerUnit, y: view.top + u.y * view.pxPerUnit };
}

export function toUnits(view: PlotView, px: Point): Point {
  return { x: (px.x - view.left) / view.pxPerUnit, y: (px.y - view.top) / view.pxPerUnit };
}

export interface Fit {
  /** Css size of the <canvas> element, rulers included. */
  width: number;
  height: number;
  view: PlotView;
}

/**
 * Fits the plot (and its rulers) into the space available.
 * `availableH` is `null` when the page may grow taller instead (small screens).
 */
export function fitPlot(
  availableW: number,
  availableH: number | null,
  canvas: { width: number; height: number },
  margins: Margins,
): Fit {
  const ratio = canvas.width / canvas.height;
  const byWidth = availableW - margins.left - margins.right;
  const byHeight = availableH === null ? Infinity : (availableH - margins.top - margins.bottom) * ratio;
  const width = Math.max(120, Math.floor(Math.min(byWidth, byHeight)));
  const height = Math.round(width / ratio);
  return {
    width: width + margins.left + margins.right,
    height: height + margins.top + margins.bottom,
    view: { left: margins.left, top: margins.top, width, height, pxPerUnit: width / canvas.width },
  };
}

/** Size of the scale handle at a selected device's bottom-right corner, css px. */
export const HANDLE = 12;

export type Hit = { id: string; part: 'body' | 'handle' };

/**
 * Finds what is under a pointer. `devices` are in drawing order, so the last match is the one
 * on top. The selected device's handle wins over everything else.
 */
export function hitTest(
  devices: ReadonlyArray<{ id: string; grid: Device['grid']; placement: Placement; enabled: boolean }>,
  view: PlotView,
  px: Point,
  selectedId: string | null,
): Hit | null {
  const rectPx = (d: (typeof devices)[number]): Rect => {
    const r = deviceRect(d.grid, d.placement);
    const tl = toPx(view, { x: r.x, y: r.y });
    // Tiny devices stay easy to grab.
    const w = Math.max(r.w * view.pxPerUnit, 14);
    const h = Math.max(r.h * view.pxPerUnit, 14);
    return { x: tl.x, y: tl.y, w, h };
  };
  const inside = (r: Rect, pad: number) =>
    px.x >= r.x - pad && px.x <= r.x + r.w + pad && px.y >= r.y - pad && px.y <= r.y + r.h + pad;

  const selected = devices.find((d) => d.id === selectedId);
  if (selected && selected.enabled) {
    const r = rectPx(selected);
    const corner = { x: r.x + r.w, y: r.y + r.h };
    if (Math.abs(px.x - corner.x) <= HANDLE && Math.abs(px.y - corner.y) <= HANDLE) {
      return { id: selected.id, part: 'handle' };
    }
  }
  for (let i = devices.length - 1; i >= 0; i--) {
    const d = devices[i];
    if (d && d.enabled && inside(rectPx(d), 3)) return { id: d.id, part: 'body' };
  }
  // Disabled devices can still be selected (to switch them back on) but never sit on top of live ones.
  for (let i = devices.length - 1; i >= 0; i--) {
    const d = devices[i];
    if (d && !d.enabled && inside(rectPx(d), 3)) return { id: d.id, part: 'body' };
  }
  return null;
}

/** New placement while a device is dragged by its body. Positions are whole canvas pixels. */
export function dragMove(start: Placement, startPointer: Point, pointer: Point, snap: boolean): Placement {
  let x = start.x + (pointer.x - startPointer.x);
  let y = start.y + (pointer.y - startPointer.y);
  if (snap) {
    x = snapTo(x, 5);
    y = snapTo(y, 5);
  }
  return clampPlacement({ x: Math.round(x), y: Math.round(y), scale: start.scale });
}

/**
 * New placement while the corner handle is dragged. The corner follows the pointer as closely as
 * a uniform scale allows (least squares along the device's diagonal), so long strips and square
 * fans both feel right. The top-left corner stays where it is.
 */
export function dragScale(grid: Device['grid'], start: Placement, pointer: Point, snap: boolean): Placement {
  const dx = pointer.x - start.x;
  const dy = pointer.y - start.y;
  const scale = (dx * grid.w + dy * grid.h) / (grid.w * grid.w + grid.h * grid.h);
  const rounded = snap ? Math.max(snapTo(scale, 0.5), MIN_SCALE) : Math.round(scale * 100) / 100;
  return clampPlacement({ x: start.x, y: start.y, scale: rounded });
}

/** The slider for device size is logarithmic: strips want 1.5, keyboards 5, fans 15. */
export function scaleToSlider(scale: number): number {
  return Math.log(clamp(scale, MIN_SCALE, MAX_SCALE) / MIN_SCALE) / Math.log(MAX_SCALE / MIN_SCALE);
}

export function sliderToScale(t: number): number {
  const scale = MIN_SCALE * Math.pow(MAX_SCALE / MIN_SCALE, clamp(t, 0, 1));
  // Two significant figures are plenty for a size, and keep the numbers readable.
  return scale >= 10 ? Math.round(scale) : Math.round(scale * 100) / 100;
}

export function samePlacement(a: Placement, b: Placement, eps = 0.011): boolean {
  return Math.abs(a.x - b.x) < eps && Math.abs(a.y - b.y) < eps && Math.abs(a.scale - b.scale) < eps;
}
