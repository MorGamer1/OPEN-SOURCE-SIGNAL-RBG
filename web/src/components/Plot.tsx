import { useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent, type PointerEvent, type ReactNode } from 'react';
import { previewStore, usePreviewStats } from '../api/preview-store';
import type { Placement } from '../api/types';
import {
  clampPlacement,
  dragMove,
  dragScale,
  fitPlot,
  hitTest,
  toUnits,
  type Point,
} from '../lib/geometry';
import { fixed, plural } from '../lib/format';
import type { LayoutEditing } from '../state/useLayoutEditing';
import { MARGINS, drawScene, drawStatic, paintEffectBitmap, type PlotDevice } from './plotRender';

interface Props {
  canvas: { width: number; height: number };
  devices: PlotDevice[];
  selectedId: string | null;
  onSelect: (id: string | null) => void;
  editing: LayoutEditing;
  /** Shown over the plot when there is nothing on it yet. */
  empty?: ReactNode;
}

type Drag = {
  id: string;
  mode: 'move' | 'scale';
  start: Placement;
  grid: PlotDevice['grid'];
  pointerStart: Point;
};

function useMediaQuery(query: string): boolean {
  const [matches, setMatches] = useState(() => window.matchMedia(query).matches);
  useEffect(() => {
    const m = window.matchMedia(query);
    const on = () => setMatches(m.matches);
    on();
    m.addEventListener('change', on);
    return () => m.removeEventListener('change', on);
  }, [query]);
  return matches;
}

function useDevicePixelRatio(): number {
  const [dpr, setDpr] = useState(() => window.devicePixelRatio || 1);
  useEffect(() => {
    const on = () => setDpr(window.devicePixelRatio || 1);
    window.addEventListener('resize', on);
    return () => window.removeEventListener('resize', on);
  }, []);
  return dpr;
}

/** Height of the readout under the plot, margin included. The plot gets what is left. */
const TITLE_BLOCK = 66 + 52;

const NUDGE = 1;
const NUDGE_BIG = 10;

export function Plot({ canvas, devices, selectedId, onSelect, editing, empty }: Props) {
  const areaRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const [area, setArea] = useState({ w: 0, h: 0 });
  const [hoverId, setHoverId] = useState<string | null>(null);
  const [draggingId, setDraggingId] = useState<string | null>(null);
  const heightBounds = useMediaQuery('(min-width: 74rem)');
  const dpr = useDevicePixelRatio();

  useEffect(() => {
    const el = areaRef.current;
    if (!el) return;
    const observer = new ResizeObserver(([entry]) => {
      if (!entry) return;
      const { width, height } = entry.contentRect;
      setArea((old) => (Math.abs(old.w - width) < 1 && Math.abs(old.h - height) < 1 ? old : { w: width, h: height }));
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, []);

  const canvasW = canvas.width;
  const canvasH = canvas.height;
  const fit = useMemo(
    () => (area.w > 0 ? fitPlot(area.w, heightBounds ? area.h - TITLE_BLOCK : null, { width: canvasW, height: canvasH }, MARGINS) : null),
    [area, heightBounds, canvasW, canvasH],
  );

  // Everything the drawing needs, readable from the animation callback without re-subscribing.
  const scene = useRef({ devices, selectedId, hoverId, draggingId, fit, canvas, dpr });
  scene.current = { devices, selectedId, hoverId, draggingId, fit, canvas, dpr };

  const statics = useRef<{ key: string; bitmap: HTMLCanvasElement } | null>(null);
  const effect = useRef<{ bitmap: HTMLCanvasElement; frame: unknown } | null>(null);
  const raf = useRef(0);

  const draw = useCallback(() => {
    const el = canvasRef.current;
    const s = scene.current;
    if (!el || !s.fit) return;
    const ctx = el.getContext('2d');
    if (!ctx) return;
    const { fit: f } = s;
    const ratio = s.dpr;

    const key = `${f.width}x${f.height}@${ratio}/${s.canvas.width}x${s.canvas.height}`;
    if (statics.current?.key !== key) {
      const bitmap = statics.current?.bitmap ?? document.createElement('canvas');
      bitmap.width = Math.round(f.width * ratio);
      bitmap.height = Math.round(f.height * ratio);
      const sctx = bitmap.getContext('2d');
      if (sctx) {
        sctx.setTransform(ratio, 0, 0, ratio, 0, 0);
        sctx.clearRect(0, 0, f.width, f.height);
        drawStatic(sctx, f.view, s.canvas);
      }
      statics.current = { key, bitmap };
    }

    const frame = previewStore.get();
    if (frame) {
      if (!effect.current) effect.current = { bitmap: document.createElement('canvas'), frame: null };
      if (effect.current.frame !== frame) {
        paintEffectBitmap(effect.current.bitmap, frame);
        effect.current.frame = frame;
      }
    }

    ctx.setTransform(ratio, 0, 0, ratio, 0, 0);
    drawScene(ctx, { width: f.width, height: f.height }, f.view, statics.current.bitmap, frame ? effect.current!.bitmap : null, {
      devices: s.devices,
      selectedId: s.selectedId,
      hoverId: s.hoverId,
      draggingId: s.draggingId,
      frame,
    });
  }, []);

  const schedule = useCallback(() => {
    if (raf.current) return;
    raf.current = requestAnimationFrame(() => {
      raf.current = 0;
      draw();
    });
  }, [draw]);

  useEffect(() => previewStore.subscribe(schedule), [schedule]);
  useEffect(() => () => cancelAnimationFrame(raf.current), []);

  // Size the bitmap to the screen's pixels, then redraw. Setting width clears the canvas.
  useEffect(() => {
    const el = canvasRef.current;
    if (!el || !fit) return;
    el.width = Math.round(fit.width * dpr);
    el.height = Math.round(fit.height * dpr);
    schedule();
  }, [fit, dpr, schedule]);

  useEffect(() => {
    schedule();
  }, [devices, selectedId, hoverId, draggingId, schedule]);

  // Redraw once the font is in: labels measure their text.
  useEffect(() => {
    void document.fonts?.ready.then(schedule);
  }, [schedule]);

  const drag = useRef<Drag | null>(null);

  const local = (e: PointerEvent): Point => {
    const r = e.currentTarget.getBoundingClientRect();
    return { x: e.clientX - r.left, y: e.clientY - r.top };
  };

  const onPointerDown = (e: PointerEvent<HTMLCanvasElement>) => {
    if (!fit || (e.pointerType === 'mouse' && e.button !== 0)) return;
    const p = local(e);
    const hit = hitTest(devices, fit.view, p, selectedId);
    e.currentTarget.focus();
    if (!hit) {
      onSelect(null);
      return;
    }
    const device = devices.find((d) => d.id === hit.id);
    if (!device) return;
    onSelect(hit.id);
    if (!device.enabled) return; // a switched-off device can be selected but not moved
    e.currentTarget.setPointerCapture(e.pointerId);
    drag.current = {
      id: hit.id,
      mode: hit.part === 'handle' ? 'scale' : 'move',
      start: device.placement,
      grid: device.grid,
      pointerStart: toUnits(fit.view, p),
    };
    editing.begin(hit.id);
    setDraggingId(hit.id);
  };

  const onPointerMove = (e: PointerEvent<HTMLCanvasElement>) => {
    if (!fit) return;
    const p = local(e);
    const d = drag.current;
    if (d) {
      const units = toUnits(fit.view, p);
      const next = d.mode === 'move' ? dragMove(d.start, d.pointerStart, units, e.shiftKey) : dragScale(d.grid, d.start, units, e.shiftKey);
      editing.change(d.id, next);
      return;
    }
    const hit = hitTest(devices, fit.view, p, selectedId);
    setHoverId((old) => (old === (hit?.id ?? null) ? old : (hit?.id ?? null)));
    e.currentTarget.style.cursor = hit ? (hit.part === 'handle' ? 'nwse-resize' : 'grab') : 'default';
  };

  const finish = (e: PointerEvent<HTMLCanvasElement>) => {
    const d = drag.current;
    if (!d) return;
    drag.current = null;
    setDraggingId(null);
    editing.end(d.id);
    if (e.currentTarget.hasPointerCapture(e.pointerId)) e.currentTarget.releasePointerCapture(e.pointerId);
  };

  const onKeyDown = (e: KeyboardEvent<HTMLCanvasElement>) => {
    if (e.key === 'Escape') {
      onSelect(null);
      return;
    }
    const device = devices.find((d) => d.id === selectedId);
    if (!device || !device.enabled) return;
    const step = e.shiftKey ? NUDGE_BIG : NUDGE;
    const p = device.placement;
    let next: Placement | null = null;
    switch (e.key) {
      case 'ArrowLeft':
        next = { ...p, x: p.x - step };
        break;
      case 'ArrowRight':
        next = { ...p, x: p.x + step };
        break;
      case 'ArrowUp':
        next = { ...p, y: p.y - step };
        break;
      case 'ArrowDown':
        next = { ...p, y: p.y + step };
        break;
      case '+':
      case '=':
        next = { ...p, scale: Math.round(p.scale * (e.shiftKey ? 1.25 : 1.05) * 100) / 100 };
        break;
      case '-':
      case '_':
        next = { ...p, scale: Math.round((p.scale / (e.shiftKey ? 1.25 : 1.05)) * 100) / 100 };
        break;
      default:
        return;
    }
    e.preventDefault();
    editing.begin(device.id);
    editing.change(device.id, clampPlacement(next));
    editing.end(device.id);
  };

  const stats = usePreviewStats();
  const ledTotal = devices.reduce((n, d) => (d.enabled ? n + d.leds.length : n), 0);
  const enabled = devices.filter((d) => d.enabled).length;

  return (
    <div ref={areaRef} className="flex min-h-0 flex-1 justify-center">
      {fit && (
        <div className="shrink-0" style={{ width: fit.width }}>
          <div className="relative" style={{ width: fit.width, height: fit.height }}>
            <canvas
              ref={canvasRef}
              tabIndex={0}
              aria-label={`Light plot. ${plural(devices.length, 'device')} placed over the running effect. Arrow keys move the selected device, plus and minus resize it, Shift takes bigger steps.`}
              className="block touch-none"
              style={{ width: fit.width, height: fit.height }}
              onPointerDown={onPointerDown}
              onPointerMove={onPointerMove}
              onPointerUp={finish}
              onPointerCancel={finish}
              onPointerLeave={() => setHoverId(null)}
              onKeyDown={onKeyDown}
            />
            {empty && (
              <div
                className="absolute flex items-center justify-center p-6 text-center"
                style={{ left: MARGINS.left, top: MARGINS.top, width: fit.view.width, height: fit.view.height }}
              >
                {empty}
              </div>
            )}
          </div>

          <dl
            className="mt-3 grid grid-cols-2 gap-px border border-hairline bg-hairline sm:grid-cols-5"
            style={{ width: fit.view.width, marginLeft: MARGINS.left }}
          >
            <Cell label="Canvas" value={`${canvas.width} × ${canvas.height}`} />
            <Cell label="Devices" value={`${enabled}${enabled === devices.length ? '' : ` of ${devices.length}`}`} />
            <Cell label="LEDs" value={String(ledTotal)} />
            <Cell label="Frame rate" value={stats ? `${fixed(stats.fps, 1)} fps` : '—'} />
            <Cell label="Frame time" value={stats ? `${fixed(stats.frameMicros / 1000, 2)} ms` : '—'} />
          </dl>
          <p className="mt-3 text-meta text-muted" style={{ width: fit.view.width, marginLeft: MARGINS.left }}>
            Drag a device to move it and its corner to resize.
            <span className="pointer-coarse:hidden"> Hold Shift to snap. With a device selected, the arrow keys nudge it and + and − resize it.</span>
          </p>
        </div>
      )}
    </div>
  );
}

function Cell({ label, value }: { label: string; value: string }) {
  return (
    <div className="bg-panel px-3 py-1.5 max-sm:last:col-span-2">
      <dt className="text-meta text-faint">{label}</dt>
      <dd className="m-0 text-title font-medium">{value}</dd>
    </div>
  );
}
