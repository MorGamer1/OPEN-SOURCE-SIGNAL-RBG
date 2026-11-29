import type { PartConfig, PartShape } from '../api/types';

export type ParsedParts = { ok: true; parts: PartConfig[] } | { ok: false; error: string };

const SHAPES: readonly PartShape[] = ['strip', 'ring'];
const WHOLE_NUMBER = /^\d+$/;

/**
 * Reads the parts a person typed: one per line, "name, first LED, last LED, ring or strip".
 * LEDs are numbered from 1 and both ends count, so "Fan 1, 1, 12" is the first twelve LEDs. The
 * shape may be left out (a strip). Blank lines and lines starting with # are ignored.
 *
 * The daemon and its settings count from 0 as `first` and `count`; this is the only place that
 * converts, so people never see those numbers.
 *
 * With `total` (the LEDs the device has) the ranges are checked here, in the words a person uses.
 * The daemon checks them again.
 */
export function parseParts(text: string, total?: number): ParsedParts {
  const parts: PartConfig[] = [];
  const lines = text.split(/\r?\n/);
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i]!.trim();
    if (line === '' || line.startsWith('#')) continue;
    const where = `Line ${i + 1}`;
    const cells = line.split(',').map((cell) => cell.trim());
    if (cells.length < 3 || cells.length > 4) {
      return { ok: false, error: `${where}: write the name, the first LED and the last LED, then ring or strip if you like, separated by commas. For example: Fan 1, 1, 12, ring` };
    }
    const [name = '', fromText = '', toText = '', shapeText = 'strip'] = cells;
    if (name === '') return { ok: false, error: `${where}: the part needs a name.` };
    if (!WHOLE_NUMBER.test(fromText) || Number(fromText) < 1) return { ok: false, error: `${where}: "${fromText}" is not a LED number. LEDs are numbered from 1.` };
    if (!WHOLE_NUMBER.test(toText) || Number(toText) < 1) return { ok: false, error: `${where}: "${toText}" is not a LED number. LEDs are numbered from 1.` };
    const from = Number(fromText);
    const to = Number(toText);
    if (to < from) return { ok: false, error: `${where}: the last LED (${to}) comes before the first LED (${from}).` };
    if (total !== undefined && to > total) return { ok: false, error: `${where}: LED ${to} does not exist. This device has LEDs 1 to ${total}.` };
    const shape = shapeText.toLowerCase();
    if (!(SHAPES as readonly string[]).includes(shape)) return { ok: false, error: `${where}: the shape is "ring" or "strip", not "${shapeText}".` };
    parts.push({ name, first: from - 1, count: to - from + 1, shape: shape as PartShape });
  }

  const seen = new Map<string, string>();
  for (const p of parts) {
    const key = p.name.toLowerCase();
    const first = seen.get(key);
    if (first !== undefined) return { ok: false, error: `Two parts are called "${first}". Give each its own name.` };
    seen.set(key, p.name);
  }
  const byStart = [...parts].sort((a, b) => a.first - b.first);
  for (let i = 1; i < byStart.length; i++) {
    const before = byStart[i - 1]!;
    const after = byStart[i]!;
    if (before.first + before.count > after.first) {
      return { ok: false, error: `"${before.name}" and "${after.name}" both use LED ${after.first + 1}. Each LED can belong to one part only.` };
    }
  }
  return { ok: true, parts };
}

/** The text a person edits for these parts: the inverse of `parseParts`. */
export function formatParts(parts: readonly PartConfig[]): string {
  return parts.map((p) => `${p.name}, ${p.first + 1}, ${p.first + p.count}, ${p.shape}`).join('\n');
}
