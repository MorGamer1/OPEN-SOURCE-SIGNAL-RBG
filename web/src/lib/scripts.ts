/** Small helpers for the script editor: what Tab does in a text box, and where lines start. */

export const INDENT = '  ';

/** What a script starts as when it is made from nothing. */
export const EMPTY_SCRIPT = `// A new effect. draw() runs once a frame: paint shapes on g.
// Settings you declare here show up as sliders:
// @param speed "Speed" number 0 10 3

fn draw(g, f) {
    g.clear(rgb(0, 0, 0));
    let x = (f.time * f.param("speed") * 30.0) % f.width;
    g.glow(x, f.height / 2, 40, hsv(f.time * 40.0, 1.0, 1.0));
}
`;

export interface Edit {
  value: string;
  start: number;
  end: number;
}

function lineBounds(value: string, start: number, end: number): { from: number; to: number } {
  const from = value.lastIndexOf('\n', start - 1) + 1;
  // A selection that ends right after a line break does not include the next line.
  const stop = end > start && value[end - 1] === '\n' ? end - 1 : end;
  const next = value.indexOf('\n', stop);
  return { from, to: next === -1 ? value.length : next };
}

/** Tab: puts two spaces at the caret, or at the start of every selected line. */
export function indent(value: string, start: number, end: number): Edit {
  if (start === end) {
    return { value: value.slice(0, start) + INDENT + value.slice(end), start: start + INDENT.length, end: start + INDENT.length };
  }
  const { from, to } = lineBounds(value, start, end);
  const lines = value.slice(from, to).split('\n');
  const text = lines.map((l) => INDENT + l).join('\n');
  return { value: value.slice(0, from) + text + value.slice(to), start: start + INDENT.length, end: end + INDENT.length * lines.length };
}

/** Shift+Tab: takes up to two spaces off the start of the selected lines. */
export function outdent(value: string, start: number, end: number): Edit {
  const { from, to } = lineBounds(value, start, end);
  const lines = value.slice(from, to).split('\n');
  let removedFirst = 0;
  let removedTotal = 0;
  const text = lines
    .map((l, i) => {
      const spaces = Math.min(INDENT.length, l.length - l.trimStart().length);
      if (i === 0) removedFirst = spaces;
      removedTotal += spaces;
      return l.slice(spaces);
    })
    .join('\n');
  return {
    value: value.slice(0, from) + text + value.slice(to),
    start: Math.max(from, start - removedFirst),
    end: Math.max(from, end - removedTotal),
  };
}

/** The position in `value` where line `line` (counted from 1) starts; the end if there are fewer lines. */
export function lineStart(value: string, line: number): number {
  let at = 0;
  for (let n = 1; n < line; n++) {
    const next = value.indexOf('\n', at);
    if (next === -1) return value.length;
    at = next + 1;
  }
  return at;
}

export function lineCount(value: string): number {
  return value.split('\n').length;
}

export function modeLabel(mode: 'draw' | 'pixel' | null): string {
  if (mode === 'draw') return 'draws shapes';
  if (mode === 'pixel') return 'per LED';
  return 'not working';
}
