import { describe, expect, it } from 'vitest';
import { formatParts, parseParts } from './parts';

const error = (text: string, total?: number) => {
  const r = parseParts(text, total);
  if (r.ok) throw new Error('expected an error');
  return r.error;
};

describe('parseParts', () => {
  it('reads "from LED, to LED" counted from 1, and defaults the shape to a strip', () => {
    const r = parseParts('Fan 1, 1, 16, ring\nStrip, 17, 46');
    expect(r).toEqual({
      ok: true,
      parts: [
        { name: 'Fan 1', first: 0, count: 16, shape: 'ring' },
        { name: 'Strip', first: 16, count: 30, shape: 'strip' },
      ],
    });
  });

  it('reads the numbers the way people write them: 1 to 120, then 121 to 140', () => {
    // The first thing a real user typed. Both ends count.
    const r = parseParts('Fan1, 1, 120, ring\nFan2, 121, 140, ring', 240);
    expect(r).toEqual({
      ok: true,
      parts: [
        { name: 'Fan1', first: 0, count: 120, shape: 'ring' },
        { name: 'Fan2', first: 120, count: 20, shape: 'ring' },
      ],
    });
  });

  it('ignores blank lines and # comments, and is relaxed about spaces and case', () => {
    const r = parseParts('\n# the pump\n  Pump ,11 ,  22 , RING \n\n');
    expect(r).toEqual({ ok: true, parts: [{ name: 'Pump', first: 10, count: 12, shape: 'ring' }] });
  });

  it('turns an empty text into no parts, which means the whole device', () => {
    expect(parseParts('')).toEqual({ ok: true, parts: [] });
    expect(parseParts('  \n# nothing\n')).toEqual({ ok: true, parts: [] });
  });

  it('says which line is wrong and why', () => {
    expect(error('Fan, 1')).toMatch(/^Line 1: write the name/);
    expect(error('Fan, 1, 8, ring\n, 9, 16')).toBe('Line 2: the part needs a name.');
    expect(error('Fan, x, 8')).toBe('Line 1: "x" is not a LED number. LEDs are numbered from 1.');
    expect(error('Fan, 0, 8')).toBe('Line 1: "0" is not a LED number. LEDs are numbered from 1.');
    expect(error('Fan, 1, -8')).toBe('Line 1: "-8" is not a LED number. LEDs are numbered from 1.');
    expect(error('Fan, 9, 4')).toBe('Line 1: the last LED (4) comes before the first LED (9).');
    expect(error('Fan, 1, 8, circle')).toBe('Line 1: the shape is "ring" or "strip", not "circle".');
    expect(error('Fan, 1, 8, ring, extra')).toMatch(/^Line 1: write the name/);
  });

  it('checks the range against the device when it knows how many LEDs it has', () => {
    expect(parseParts('Last, 240, 240', 240).ok).toBe(true);
    expect(error('Fan2, 121, 261', 240)).toBe('Line 1: LED 261 does not exist. This device has LEDs 1 to 240.');
    expect(parseParts('Fan2, 121, 261').ok).toBe(true); // no total, no check: the daemon decides
  });

  it('refuses parts that share LEDs or names, in words about LED numbers', () => {
    expect(error('A, 1, 10\nB, 10, 20')).toBe('"A" and "B" both use LED 10. Each LED can belong to one part only.');
    expect(error('B, 10, 20\nA, 1, 10')).toBe('"A" and "B" both use LED 10. Each LED can belong to one part only.');
    expect(parseParts('A, 1, 10\nB, 11, 20').ok).toBe(true);
    expect(error('Fan, 1, 4\nfan, 5, 8')).toBe('Two parts are called "Fan". Give each its own name.');
  });

  it('formats parts so that parsing them gives the same parts back', () => {
    const parts = [
      { name: 'Fan 1', first: 0, count: 16, shape: 'ring' as const },
      { name: 'Strip', first: 16, count: 30, shape: 'strip' as const },
    ];
    expect(formatParts(parts)).toBe('Fan 1, 1, 16, ring\nStrip, 17, 46, strip');
    expect(parseParts(formatParts(parts))).toEqual({ ok: true, parts });
    expect(formatParts([])).toBe('');
  });
});
