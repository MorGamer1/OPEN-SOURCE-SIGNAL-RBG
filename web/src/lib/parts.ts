import type { PartConfig, PartShape } from '../api/types';

export type ParsedParts = { ok: true; parts: PartConfig[] } | { ok: false; error: string };

const SHAPES: readonly PartShape[] = ['strip', 'ring'];
const WHOLE_NUMBER = /^\d+$/;
const TOP = /^top\s+(\d+)$/;
const CLOCKWISE = ['cw', 'clockwise'];
const COUNTER_CLOCKWISE = ['ccw', 'counter-clockwise', 'counterclockwise', 'anticlockwise', 'anti-clockwise'];

const FORMAT_HELP = 'write the name, the first LED and the last LED, then ring or strip if you like, separated by commas. For example: Fan 1, 1, 12, ring';

/**
 * Reads the parts a person typed: one per line, "name, first LED, last LED, ring or strip".
 * LEDs are numbered from 1 and both ends count, so "Fan 1, 1, 12" is the first twelve LEDs. The
 * shape may be left out (a strip). After it, a ring can say which of its LEDs is at the top
 * ("top 4") and which way the chain runs ("clockwise" or "counter-clockwise"). Blank lines and
 * lines starting with # are ignored.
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
    if (cells.length < 3 || cells.length > 6) {
      return { ok: false, error: `${where}: ${FORMAT_HELP}` };
    }
    const [name = '', fromText = '', toText = '', ...extras] = cells;
    if (name === '') return { ok: false, error: `${where}: the part needs a name.` };
    if (!WHOLE_NUMBER.test(fromText) || Number(fromText) < 1) return { ok: false, error: `${where}: "${fromText}" is not a LED number. LEDs are numbered from 1.` };
    if (!WHOLE_NUMBER.test(toText) || Number(toText) < 1) return { ok: false, error: `${where}: "${toText}" is not a LED number. LEDs are numbered from 1.` };
    const from = Number(fromText);
    const to = Number(toText);
    if (to < from) return { ok: false, error: `${where}: the last LED (${to}) comes before the first LED (${from}).` };
    if (total !== undefined && to > total) return { ok: false, error: `${where}: LED ${to} does not exist. This device has LEDs 1 to ${total}.` };
    const count = to - from + 1;

    let shape: PartShape | undefined;
    let top: number | undefined;
    let reverse: boolean | undefined;
    for (const [at, raw] of extras.entries()) {
      const word = raw.toLowerCase();
      const topMatch = TOP.exec(word);
      if (topMatch) {
        const n = Number(topMatch[1]);
        if (n < 1 || n > count) return { ok: false, error: `${where}: the top LED is number ${n} of ${count} in this part. Count from the part's first LED, which is 1.` };
        top = n - 1;
      } else if (CLOCKWISE.includes(word)) {
        reverse = false;
      } else if (COUNTER_CLOCKWISE.includes(word)) {
        reverse = true;
      } else if ((SHAPES as readonly string[]).includes(word) && shape === undefined) {
        shape = word as PartShape;
      } else if (at === 0) {
        return { ok: false, error: `${where}: the shape is "ring" or "strip", not "${raw}".` };
      } else {
        return { ok: false, error: `${where}: "${raw}" is not something I know. After the last LED you can write ring or strip, top 4 (the LED at the top of a ring), and clockwise or counter-clockwise.` };
      }
    }
    if ((top !== undefined || reverse !== undefined) && (shape ?? 'strip') !== 'ring') {
      return { ok: false, error: `${where}: the top LED and the direction are for rings. Write "ring" after the last LED, or take them out.` };
    }
    const part: PartConfig = { name, first: from - 1, count, shape: shape ?? 'strip' };
    if (top) part.top = top;
    if (reverse) part.reverse = true;
    parts.push(part);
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
  return parts
    .map((p) => {
      const cells = [p.name, String(p.first + 1), String(p.first + p.count), p.shape];
      if (p.shape === 'ring' && p.top) cells.push(`top ${p.top + 1}`);
      if (p.shape === 'ring' && p.reverse) cells.push('counter-clockwise');
      return cells.join(', ');
    })
    .join('\n');
}

/**
 * The first LED no part has taken yet (counted from 1), going by the text so far: the one after
 * the highest last LED, or 1 for an empty text. `undefined` while the text has a mistake in it,
 * because then nobody knows what is taken.
 */
export function nextFreeLed(text: string, total?: number): number | undefined {
  const r = parseParts(text, total);
  if (!r.ok) return undefined;
  return r.parts.reduce((next, p) => Math.max(next, p.first + p.count + 1), 1);
}

/** The text with one more part on its own last line. LEDs count from 1, both ends included. */
export function appendPart(text: string, part: { name: string; from: number; to: number; shape: PartShape }): string {
  const line = `${part.name.trim()}, ${part.from}, ${part.to}, ${part.shape}`;
  const body = text.replace(/\s+$/, '');
  return body === '' ? line : `${body}\n${line}`;
}
