import { describe, expect, it } from 'vitest';
import { EMPTY_SCRIPT, indent, lineCount, lineStart, modeLabel, outdent } from './scripts';

describe('indent', () => {
  it('puts two spaces at the caret', () => {
    expect(indent('ab', 1, 1)).toEqual({ value: 'a  b', start: 3, end: 3 });
  });

  it('indents every selected line and keeps the selection on the same text', () => {
    const text = 'one\ntwo\nthree';
    const result = indent(text, 1, 9); // from inside "one" to inside "three"
    expect(result.value).toBe('  one\n  two\n  three');
    expect(result.value.slice(result.start, result.end)).toBe(text.slice(1, 9).replace(/\n/g, '\n  '));
  });

  it('does not indent the line after a selection that ends at a line break', () => {
    expect(indent('one\ntwo\nthree', 0, 8).value).toBe('  one\n  two\nthree');
  });
});

describe('outdent', () => {
  it('takes up to two spaces off each selected line', () => {
    expect(outdent('  one\n   two\nthree', 0, 14).value).toBe('one\n two\nthree');
  });

  it('leaves lines with no indent alone and keeps the caret in range', () => {
    const r = outdent('one\n  two', 0, 0);
    expect(r).toEqual({ value: 'one\n  two', start: 0, end: 0 });
    const caret = outdent('  x', 3, 3);
    expect(caret).toEqual({ value: 'x', start: 1, end: 1 });
  });

  it('undoes an indent', () => {
    const text = 'a\nb\nc';
    const done = indent(text, 0, text.length);
    expect(outdent(done.value, done.start, done.end).value).toBe(text);
  });
});

describe('lines', () => {
  it('finds where a line starts, counting from 1', () => {
    const text = 'one\ntwo\nthree';
    expect([lineStart(text, 1), lineStart(text, 2), lineStart(text, 3)]).toEqual([0, 4, 8]);
    expect(lineStart(text, 99)).toBe(text.length);
    expect(lineStart(text, 0)).toBe(0);
  });

  it('counts lines', () => {
    expect([lineCount(''), lineCount('a'), lineCount('a\nb\n')]).toEqual([1, 1, 3]);
  });
});

describe('words', () => {
  it('names the ways a script works', () => {
    expect([modeLabel('draw'), modeLabel('pixel'), modeLabel(null)]).toEqual(['draws shapes', 'per LED', 'not working']);
  });

  it('starts new scripts from something that has a draw function and a setting', () => {
    expect(EMPTY_SCRIPT).toContain('fn draw(g, f)');
    expect(EMPTY_SCRIPT).toContain('// @param speed');
  });
});
