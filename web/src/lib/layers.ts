import type { BlendMode, Device, LayerState } from '../api/types';

export const BLEND_MODES: readonly { value: BlendMode; label: string; hint: string }[] = [
  { value: 'normal', label: 'Normal', hint: 'The layer covers what is below it, as much as its opacity says' },
  { value: 'add', label: 'Add', hint: 'Light on light, never darker. Good for a glow over a background' },
  { value: 'multiply', label: 'Multiply', hint: 'Darkens: black cuts holes in what is below. Good for masks' },
  { value: 'screen', label: 'Screen', hint: 'Lightens: black changes nothing' },
];

export interface TargetChoice {
  /** What is stored in the layer's targets. */
  id: string;
  label: string;
}

/**
 * The things a layer can be aimed at: each device, and for a device that is split into parts also
 * the whole device (which covers all its parts), listed before its parts.
 */
export function targetChoices(devices: readonly Pick<Device, 'id' | 'name' | 'controller'>[]): TargetChoice[] {
  const out: TargetChoice[] = [];
  const wholeAdded = new Set<string>();
  for (const d of devices) {
    const controller = d.controller;
    if (controller && controller.id !== d.id && !wholeAdded.has(controller.id)) {
      wholeAdded.add(controller.id);
      out.push({ id: controller.id, label: `${controller.name} (all parts)` });
    }
    out.push({ id: d.id, label: d.name });
  }
  return out;
}

/** Words for where a layer shows: "All devices", or the names of the ones chosen. */
export function describeTargets(targets: readonly string[], choices: readonly TargetChoice[]): string {
  if (targets.length === 0) return 'All devices';
  const names = targets.map((t) => choices.find((c) => c.id === t)?.label ?? t);
  return names.length <= 2 ? names.join(', ') : `${names.slice(0, 2).join(', ')} and ${names.length - 2} more`;
}

/** The targets with `id` added, or taken out if it was there. */
export function toggleTarget(targets: readonly string[], id: string): string[] {
  return targets.includes(id) ? targets.filter((t) => t !== id) : [...targets, id];
}

/** The layer being edited: the one chosen if it still exists, otherwise the bottom one. */
export function pickLayer(layers: readonly LayerState[], chosen: number | null): LayerState | undefined {
  return layers.find((l) => l.id === chosen) ?? layers[0];
}

/** Where a layer goes when moved one step: `up` is towards the top of the stack, which is the end of the list. */
export function stepPosition(layers: readonly LayerState[], id: number, direction: 'up' | 'down'): number | null {
  const at = layers.findIndex((l) => l.id === id);
  if (at < 0) return null;
  const to = direction === 'up' ? at + 1 : at - 1;
  return to < 0 || to >= layers.length ? null : to;
}

export function percent(opacity: number): number {
  return Math.round(Math.min(1, Math.max(0, opacity)) * 100);
}
