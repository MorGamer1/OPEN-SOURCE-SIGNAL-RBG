// Drawing for the light plot. The plot is a plan view in the manner of a lighting designer's
// drawing: the effect plays underneath like a wash, rulers show real canvas coordinates, and every
// device is outlined where it sits with its LEDs glowing in the colour the hardware is receiving.

import type { PreviewFrame } from '../api/preview';
import type { Device, Placement } from '../api/types';
import { HANDLE, deviceRect, ledPosition, toPx, type Margins, type PlotView } from '../lib/geometry';

export const MARGINS: Margins = { left: 38, top: 26, right: 12, bottom: 12 };

export interface PlotDevice {
  id: string;
  name: string;
  leds: Device['leds'];
  grid: Device['grid'];
  placement: Placement;
  enabled: boolean;
}

export interface PlotScene {
  devices: PlotDevice[];
  selectedId: string | null;
  hoverId: string | null;
  /** The device being dragged, if any: its numbers are written next to it. */
  draggingId: string | null;
  frame: PreviewFrame | null;
}

const FONT = '500 12px "Barlow Semi Condensed", system-ui, sans-serif';
const FONT_SMALL = '400 11px "Barlow Semi Condensed", system-ui, sans-serif';
const PASTEBOARD = '#0d0f12';
const FAINT = '#7d8594';

const css = new Map<number, string>();
function rgb(r: number, g: number, b: number): string {
  const key = (r << 16) | (g << 8) | b;
  let value = css.get(key);
  if (value === undefined) {
    if (css.size > 8192) css.clear();
    value = `rgb(${r} ${g} ${b})`;
    css.set(key, value);
  }
  return value;
}

/** Rulers and grid. They never change while the size stays the same, so they are drawn once. */
export function drawStatic(
  ctx: CanvasRenderingContext2D,
  view: PlotView,
  canvas: { width: number; height: number },
): void {
  const { left, top, width, height, pxPerUnit } = view;
  const fine = pxPerUnit >= 1.4;
  const minor = fine ? 10 : 25;
  const major = fine ? 50 : 100;

  ctx.lineWidth = 1;
  for (let u = 0; u <= canvas.width; u += minor) {
    const x = Math.round(left + u * pxPerUnit) + 0.5;
    ctx.strokeStyle = u % major === 0 ? 'rgb(255 255 255 / 0.10)' : 'rgb(255 255 255 / 0.04)';
    ctx.beginPath();
    ctx.moveTo(x, top);
    ctx.lineTo(x, top + height);
    ctx.stroke();
  }
  for (let v = 0; v <= canvas.height; v += minor) {
    const y = Math.round(top + v * pxPerUnit) + 0.5;
    ctx.strokeStyle = v % major === 0 ? 'rgb(255 255 255 / 0.10)' : 'rgb(255 255 255 / 0.04)';
    ctx.beginPath();
    ctx.moveTo(left, y);
    ctx.lineTo(left + width, y);
    ctx.stroke();
  }

  // The sheet's edge.
  ctx.strokeStyle = 'rgb(255 255 255 / 0.22)';
  ctx.strokeRect(left - 0.5, top - 0.5, width + 1, height + 1);

  // Rulers: ticks at every grid line, a number at every major one.
  ctx.fillStyle = FAINT;
  ctx.strokeStyle = FAINT;
  ctx.font = FONT_SMALL;
  ctx.textBaseline = 'alphabetic';
  ctx.textAlign = 'left';
  for (let u = 0; u <= canvas.width; u += minor) {
    const x = Math.round(left + u * pxPerUnit) + 0.5;
    const isMajor = u % major === 0;
    ctx.beginPath();
    ctx.moveTo(x, top - 3);
    ctx.lineTo(x, top - (isMajor ? 9 : 6));
    ctx.stroke();
    if (isMajor) ctx.fillText(String(u), x + 3, top - 11);
  }
  ctx.textAlign = 'right';
  for (let v = 0; v <= canvas.height; v += minor) {
    const y = Math.round(top + v * pxPerUnit) + 0.5;
    const isMajor = v % major === 0;
    ctx.beginPath();
    ctx.moveTo(left - 3, y);
    ctx.lineTo(left - (isMajor ? 9 : 6), y);
    ctx.stroke();
    if (isMajor) ctx.fillText(String(v), left - 12, y + 4);
  }
}

/** Puts the daemon's small RGB preview into a bitmap the plot can scale up. */
export function paintEffectBitmap(target: HTMLCanvasElement, frame: PreviewFrame): void {
  if (target.width !== frame.width || target.height !== frame.height) {
    target.width = frame.width;
    target.height = frame.height;
  }
  const ctx = target.getContext('2d');
  if (!ctx) return;
  const image = ctx.createImageData(frame.width, frame.height);
  const out = image.data;
  const src = frame.canvas;
  for (let i = 0, j = 0; i < src.length; i += 3, j += 4) {
    out[j] = src[i]!;
    out[j + 1] = src[i + 1]!;
    out[j + 2] = src[i + 2]!;
    out[j + 3] = 255;
  }
  ctx.putImageData(image, 0, 0);
}

export function drawScene(
  ctx: CanvasRenderingContext2D,
  size: { width: number; height: number },
  view: PlotView,
  statics: CanvasImageSource | null,
  effect: CanvasImageSource | null,
  scene: PlotScene,
): void {
  ctx.globalAlpha = 1;
  ctx.globalCompositeOperation = 'source-over';
  ctx.fillStyle = PASTEBOARD;
  ctx.fillRect(0, 0, size.width, size.height);

  // The effect, dimmed so that the LEDs (which show the very same colours) stand out above it.
  ctx.fillStyle = '#000';
  ctx.fillRect(view.left, view.top, view.width, view.height);
  if (effect) {
    ctx.imageSmoothingEnabled = true;
    ctx.imageSmoothingQuality = 'high';
    ctx.drawImage(effect, view.left, view.top, view.width, view.height);
    ctx.fillStyle = 'rgb(13 15 18 / 0.64)';
    ctx.fillRect(view.left, view.top, view.width, view.height);
  }
  if (statics) ctx.drawImage(statics, 0, 0, size.width, size.height);

  const { devices, frame } = scene;

  // Glows add up where LEDs sit close together, so they go on first, together.
  ctx.globalCompositeOperation = 'lighter';
  for (const d of devices) {
    if (!d.enabled) continue;
    const colours = frame?.devices.get(d.id);
    if (!colours) continue;
    const r = ledRadius(d, view);
    if (r < 1.6) continue;
    ctx.globalAlpha = 0.22;
    // Dense devices get a tighter glow, or neighbouring LEDs would merge into one bright slab.
    const glow = Math.min(r * 2.3, d.placement.scale * view.pxPerUnit * 0.7);
    for (let i = 0; i < d.leds.length; i++) {
      const led = d.leds[i]!;
      const c = toPx(view, ledPosition(led, d.placement));
      ctx.fillStyle = rgb(colours[i * 3]!, colours[i * 3 + 1]!, colours[i * 3 + 2]!);
      ctx.beginPath();
      ctx.arc(c.x, c.y, glow, 0, Math.PI * 2);
      ctx.fill();
    }
  }
  ctx.globalCompositeOperation = 'source-over';
  ctx.globalAlpha = 1;

  for (const d of devices) {
    if (!d.enabled) continue;
    const colours = frame?.devices.get(d.id);
    const r = ledRadius(d, view);
    for (let i = 0; i < d.leds.length; i++) {
      const led = d.leds[i]!;
      const c = toPx(view, ledPosition(led, d.placement));
      if (r >= 2.2) {
        ctx.fillStyle = 'rgb(8 9 12 / 0.85)';
        ctx.beginPath();
        ctx.arc(c.x, c.y, r + 0.9, 0, Math.PI * 2);
        ctx.fill();
      }
      ctx.fillStyle = colours ? rgb(colours[i * 3]!, colours[i * 3 + 1]!, colours[i * 3 + 2]!) : 'rgb(255 255 255 / 0.22)';
      ctx.beginPath();
      ctx.arc(c.x, c.y, r, 0, Math.PI * 2);
      ctx.fill();
    }
  }

  // Outlines, labels and handles go over the LEDs.
  for (const d of devices) {
    const rect = deviceRect(d.grid, d.placement);
    const tl = toPx(view, { x: rect.x, y: rect.y });
    const w = rect.w * view.pxPerUnit;
    const h = rect.h * view.pxPerUnit;
    const selected = d.id === scene.selectedId;
    const hovered = d.id === scene.hoverId;

    ctx.save();
    if (!d.enabled) ctx.setLineDash([4, 3]);
    ctx.lineWidth = selected ? 1.5 : 1;
    ctx.strokeStyle = selected ? '#fff' : hovered ? 'rgb(255 255 255 / 0.7)' : d.enabled ? 'rgb(255 255 255 / 0.34)' : 'rgb(255 255 255 / 0.3)';
    if (selected) {
      ctx.shadowColor = 'rgb(255 255 255 / 0.55)';
      ctx.shadowBlur = 10;
    }
    ctx.strokeRect(Math.round(tl.x) + 0.5, Math.round(tl.y) + 0.5, Math.max(w, 1), Math.max(h, 1));
    ctx.restore();
  }

  drawLabels(ctx, view, devices, scene.selectedId, scene.hoverId);

  const selected = devices.find((d) => d.id === scene.selectedId);
  if (selected) drawSelection(ctx, view, selected);

  const dragging = devices.find((d) => d.id === scene.draggingId);
  if (dragging) drawReadout(ctx, size, view, dragging);
}

function ledRadius(d: PlotDevice, view: PlotView): number {
  const cell = d.placement.scale * view.pxPerUnit;
  return Math.min(6.5, Math.max(1.1, cell * 0.34));
}

interface Box {
  x: number;
  y: number;
  w: number;
  h: number;
}

const LABEL_H = 17;

const overlaps = (a: Box, b: Box) => a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;

/**
 * Every device carries a name tag. A tag goes above its device if there is room on the plot,
 * else below, else inside, and it never covers another tag. A tag that finds no free spot is left
 * out until its device is hovered or selected, which always shows it on top. The selected device
 * is placed first, then the hovered one, so they get the best spots.
 */
function drawLabels(ctx: CanvasRenderingContext2D, view: PlotView, devices: PlotDevice[], selectedId: string | null, hoverId: string | null) {
  ctx.font = FONT;
  const bounds: Box = { x: view.left, y: view.top, w: view.width, h: view.height };
  const inside = (b: Box) => b.x >= bounds.x && b.y >= bounds.y && b.x + b.w <= bounds.x + bounds.w && b.y + b.h <= bounds.y + bounds.h;
  const placed: Box[] = [];
  const rank = (d: PlotDevice) => (d.id === selectedId ? 0 : d.id === hoverId ? 1 : 2);
  const order = [...devices].sort((a, b) => rank(a) - rank(b));
  const drawn: { box: Box; d: PlotDevice; text: string }[] = [];

  for (const d of order) {
    const rect = deviceRect(d.grid, d.placement);
    const tl = toPx(view, { x: rect.x, y: rect.y });
    const rh = rect.h * view.pxPerUnit;
    const text = d.enabled ? d.name : `${d.name} (off)`;
    const w = Math.ceil(ctx.measureText(text).width) + 10;
    const x = Math.min(Math.max(tl.x, bounds.x), Math.max(bounds.x, bounds.x + bounds.w - w));
    const candidates: Box[] = [
      { x, y: tl.y - LABEL_H - 4, w, h: LABEL_H },
      { x, y: tl.y + rh + 4, w, h: LABEL_H },
      { x: x + 4, y: tl.y + 4, w, h: LABEL_H },
      { x: x + 4, y: tl.y + rh - LABEL_H - 4, w, h: LABEL_H },
    ];
    let box = candidates.find((c) => inside(c) && !placed.some((p) => overlaps(c, p)));
    if (!box && rank(d) < 2) box = candidates.find(inside) ?? candidates[2]!;
    if (!box) continue;
    placed.push(box);
    drawn.push({ box, d, text });
  }

  // Selected and hovered tags are drawn last so they sit on top of anything they overlap.
  drawn.sort((a, b) => rank(b.d) - rank(a.d));
  for (const { box, d, text } of drawn) {
    const selected = d.id === selectedId;
    ctx.fillStyle = selected ? '#fff' : 'rgb(13 15 18 / 0.86)';
    ctx.fillRect(Math.round(box.x), Math.round(box.y), box.w, box.h);
    ctx.fillStyle = selected ? '#0d0f12' : d.enabled ? '#d5dae2' : FAINT;
    ctx.textAlign = 'left';
    ctx.textBaseline = 'middle';
    ctx.fillText(text, Math.round(box.x) + 5, Math.round(box.y) + box.h / 2 + 0.5);
  }
}

function drawSelection(ctx: CanvasRenderingContext2D, view: PlotView, d: PlotDevice) {
  const rect = deviceRect(d.grid, d.placement);
  const tl = toPx(view, { x: rect.x, y: rect.y });
  const w = rect.w * view.pxPerUnit;
  const h = rect.h * view.pxPerUnit;
  const pad = 4;
  const len = 8;
  ctx.strokeStyle = '#fff';
  ctx.lineWidth = 2;
  const corners: [number, number, number, number][] = [
    [tl.x - pad, tl.y - pad, 1, 1],
    [tl.x + w + pad, tl.y - pad, -1, 1],
    [tl.x - pad, tl.y + h + pad, 1, -1],
    [tl.x + w + pad, tl.y + h + pad, -1, -1],
  ];
  for (const [x, y, dx, dy] of corners) {
    ctx.beginPath();
    ctx.moveTo(x + dx * len, y);
    ctx.lineTo(x, y);
    ctx.lineTo(x, y + dy * len);
    ctx.stroke();
  }
  if (d.enabled) {
    const s = HANDLE - 3;
    ctx.fillStyle = '#fff';
    ctx.fillRect(Math.round(tl.x + w - s / 2), Math.round(tl.y + h - s / 2), s, s);
    ctx.strokeStyle = PASTEBOARD;
    ctx.lineWidth = 1;
    ctx.strokeRect(Math.round(tl.x + w - s / 2) + 0.5, Math.round(tl.y + h - s / 2) + 0.5, s - 1, s - 1);
  }
}

function drawReadout(ctx: CanvasRenderingContext2D, size: { width: number; height: number }, view: PlotView, d: PlotDevice) {
  const rect = deviceRect(d.grid, d.placement);
  const tl = toPx(view, { x: rect.x, y: rect.y });
  const h = rect.h * view.pxPerUnit;
  const text = `x ${Math.round(d.placement.x)}   y ${Math.round(d.placement.y)}   size ${d.placement.scale}`;
  ctx.font = FONT;
  const w = Math.ceil(ctx.measureText(text).width) + 10;
  const x = Math.min(Math.max(tl.x, 2), Math.max(2, size.width - w - 2));
  const y = Math.min(tl.y + h + 8, size.height - 19);
  ctx.fillStyle = 'rgb(13 15 18 / 0.92)';
  ctx.fillRect(Math.round(x), Math.round(y), w, 17);
  ctx.fillStyle = '#fff';
  ctx.textAlign = 'left';
  ctx.textBaseline = 'middle';
  ctx.fillText(text, Math.round(x) + 5, Math.round(y) + 9);
}
