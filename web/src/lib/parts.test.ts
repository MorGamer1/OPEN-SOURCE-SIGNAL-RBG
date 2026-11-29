import { describe, expect, it } from 'vitest';
import { formatParts, parseParts } from './parts';

describe('parseParts', () => {
  it('reads one part per line and defaults the shape to a strip', () => {
    const r = parseParts('Fan 1, 0, 16, ring\nStrip, 16, 30');
    expect(r).toEqual({
      ok: true,
      parts: [
        { name: 'Fan 1', first: 0, count: 16, shape: 'ring' },
        { name: 'Strip', first: 16, count: 30, shape: 'strip' },
      ],
    });
  });

  it('ignores blank lines and # comments, and is relaxed about spaces and case', () => {
    const r = parseParts('\n# the pump\n  Pump ,10 ,  12 , RING \n\n');
    expect(r).toEqual({ ok: true, parts: [{ name: 'Pump', first: 10, count: 12, shape: 'ring' }] });
  });

  it('turns an empty text into no parts, which means the whole device', () => {
    expect(parseParts('')).toEqual({ ok: true, parts: [] });
    expect(parseParts('  \n# nothing\n')).toEqual({ ok: true, parts: [] });
  });

  it('says which line is wrong and why', () => {
    const error = (text: string) => {
      const r = parseParts(text);
      if (r.ok) throw new Error('expected an error');
      return r.error;
    };
    expect(error('Fan, 0')).toMatch(/^Line 1: write the name/);
    expect(error('Fan, 0, 8, ring\n, 8, 8')).toBe('Line 2: the part needs a name.');
    expect(error('Fan, x, 8')).toBe('Line 1: "x" is not a LED number. Count from 0.');
    expect(error('Fan, -1, 8')).toBe('Line 1: "-1" is not a LED number. Count from 0.');
    expect(error('Fan, 0, 0')).toBe('Line 1: "0" is not a number of LEDs. Use 1 or more.');
    expect(error('Fan, 0, 8, circle')).toBe('Line 1: the shape is "ring" or "strip", not "circle".');
    expect(error('Fan, 0, 8, ring, extra')).toMatch(/^Line 1: write the name/);
  });

  it('formats parts so that parsing them gives the same parts back', () => {
    const parts = [
      { name: 'Fan 1', first: 0, count: 16, shape: 'ring' as const },
      { name: 'Strip', first: 16, count: 30, shape: 'strip' as const },
    ];
    expect(formatParts(parts)).toBe('Fan 1, 0, 16, ring\nStrip, 16, 30, strip');
    expect(parseParts(formatParts(parts))).toEqual({ ok: true, parts });
    expect(formatParts([])).toBe('');
  });
});
