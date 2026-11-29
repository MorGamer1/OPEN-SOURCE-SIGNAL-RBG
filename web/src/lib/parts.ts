import type { PartConfig, PartShape } from '../api/types';

export type ParsedParts = { ok: true; parts: PartConfig[] } | { ok: false; error: string };

const SHAPES: readonly PartShape[] = ['strip', 'ring'];
const WHOLE_NUMBER = /^\d+$/;

/**
 * Reads the parts a person typed: one per line, "name, first LED, how many LEDs, ring or strip".
 * The shape may be left out (a strip). Blank lines and lines starting with # are ignored.
 * Checks the shape of each line only; the daemon checks the parts against the device.
 */
export function parseParts(text: string): ParsedParts {
  const parts: PartConfig[] = [];
  const lines = text.split(/\r?\n/);
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i]!.trim();
    if (line === '' || line.startsWith('#')) continue;
    const where = `Line ${i + 1}`;
    const cells = line.split(',').map((cell) => cell.trim());
    if (cells.length < 3 || cells.length > 4) {
      return { ok: false, error: `${where}: write the name, the first LED and how many LEDs, then ring or strip if you like, separated by commas.` };
    }
    const [name = '', firstText = '', countText = '', shapeText = 'strip'] = cells;
    if (name === '') return { ok: false, error: `${where}: the part needs a name.` };
    if (!WHOLE_NUMBER.test(firstText)) return { ok: false, error: `${where}: "${firstText}" is not a LED number. Count from 0.` };
    if (!WHOLE_NUMBER.test(countText) || Number(countText) < 1) return { ok: false, error: `${where}: "${countText}" is not a number of LEDs. Use 1 or more.` };
    const shape = shapeText.toLowerCase();
    if (!(SHAPES as readonly string[]).includes(shape)) return { ok: false, error: `${where}: the shape is "ring" or "strip", not "${shapeText}".` };
    parts.push({ name, first: Number(firstText), count: Number(countText), shape: shape as PartShape });
  }
  return { ok: true, parts };
}

/** The text a person edits for these parts: the inverse of `parseParts`. */
export function formatParts(parts: readonly PartConfig[]): string {
  return parts.map((p) => `${p.name}, ${p.first}, ${p.count}, ${p.shape}`).join('\n');
}
