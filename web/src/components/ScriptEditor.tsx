import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { api } from '../api/client';
import type { ScriptReport } from '../api/types';
import { indent, lineCount, lineStart, modeLabel, outdent } from '../lib/scripts';
import { describeError, useToast } from '../state/toasts';

const CHECK_AFTER_MS = 350;
const LINE_HEIGHT = 20;

const REFERENCE = `fn draw(g, f)           runs once a frame: paint shapes on the canvas g
fn pixel(x, y, f)       runs for every LED: return its colour (it wins if both exist)

g.clear(c)  g.fade(0.9)  g.blend("add")        // "normal" "add" "multiply" "screen"
g.rect(x, y, w, h, c)      g.circle(x, y, r, c)      g.ring(x, y, r, thickness, c)
g.line(x1, y1, x2, y2, thickness, c)    g.triangle(x1, y1, x2, y2, x3, y3, c)
g.glow(x, y, r, c)         g.gradient(x, y, w, h, c1, c2, angle)    g.dot(x, y, c)   g.at(x, y)

rgb(r, g, b)  rgba(r, g, b, a)  hsv(hue, s, v)  hsva(h, s, v, a)  color("#ff8800")
mix(c1, c2, t)   c.alpha(0.5)   c.dim(0.5)   c.r  c.g  c.b  c.a

f.time  f.dt  f.width  f.height              seconds, seconds per frame, the canvas size (320 x 200)
f.level  f.bass  f.mid  f.treble  f.beat     the sound, 0 to 1 (beat jumps to 1 on a drum hit)
f.band(i)  f.bands                           16 bands of the sound, low to high
f.param("name")                              a setting you declared
f.remember("k", v)  f.recall("k", default)   keep something from frame to frame

sin cos tan asin acos atan atan2(y, x) sqrt abs floor ceil round fract exp ln pow(a, b)
min max clamp(x, lo, hi) lerp(a, b, t) smoothstep(a, b, x) dist(x1, y1, x2, y2) hypot sign
int(x) float(x) noise(x, y) random() random_range(a, b) PI() TAU()

// @param name "Label" number 0 10 3        also: hue 200 | bool true | color #ff2d55 | list a|b|c a`;

/**
 * Writes and checks a script. The text is checked as you type (nothing is saved or run for that);
 * Save keeps it, and a script that is running changes at once. A script that is wrong can be saved
 * too, so it can be finished a bit at a time: the lights keep the last version that worked.
 */
export function ScriptEditor({ name, onClose, onUse }: { name: string | null; onClose: () => void; onUse: (name: string) => void }) {
  const toast = useToast();
  const dialog = useRef<HTMLDialogElement>(null);
  const area = useRef<HTMLTextAreaElement>(null);
  const gutter = useRef<HTMLPreElement>(null);
  const [source, setSource] = useState('');
  const [saved, setSaved] = useState('');
  const [report, setReport] = useState<ScriptReport | null>(null);
  const [loading, setLoading] = useState(false);
  const [busy, setBusy] = useState(false);
  const [sure, setSure] = useState(false);
  const checking = useRef(0);

  const dirty = source !== saved;

  // Open and close with the name, and load the script.
  useEffect(() => {
    const el = dialog.current;
    if (!el) return;
    if (name === null) {
      if (el.open) el.close();
      return;
    }
    setLoading(true);
    setReport(null);
    setSure(false);
    if (!el.open) el.showModal();
    let current = true;
    api
      .getScript(name)
      .then((s) => {
        if (!current) return;
        setSource(s.source);
        setSaved(s.source);
      })
      .catch((e: unknown) => toast(describeError(e)))
      .finally(() => current && setLoading(false));
    return () => {
      current = false;
    };
  }, [name, toast]);

  // Check what is typed, a moment after typing stops.
  useEffect(() => {
    if (name === null || loading) return;
    const ticket = ++checking.current;
    const timer = setTimeout(() => {
      api
        .checkScript(source)
        .then((r) => ticket === checking.current && setReport(r))
        .catch(() => undefined);
    }, CHECK_AFTER_MS);
    return () => clearTimeout(timer);
  }, [source, name, loading]);

  const save = useCallback(async () => {
    if (name === null || busy) return;
    setBusy(true);
    try {
      const r = await api.putScript(name, source);
      setSaved(source);
      setReport(r);
    } catch (e) {
      toast(describeError(e));
    } finally {
      setBusy(false);
    }
  }, [name, source, busy, toast]);

  const close = () => {
    if (dirty && !sure) {
      setSure(true);
      setTimeout(() => setSure(false), 4000);
      return;
    }
    setSure(false);
    onClose();
  };

  const goToLine = (line: number) => {
    const el = area.current;
    if (!el) return;
    const at = lineStart(source, line);
    el.focus();
    el.setSelectionRange(at, at);
    el.scrollTop = Math.max(0, (line - 4) * LINE_HEIGHT);
  };

  const errorLine = report?.error?.line ?? null;
  const numbers = useMemo(() => Array.from({ length: lineCount(source) }, (_, i) => i + 1), [source]);

  const onKeyDown = (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
    const el = e.currentTarget;
    if (e.key === 'Tab') {
      e.preventDefault();
      const edit = e.shiftKey ? outdent(el.value, el.selectionStart, el.selectionEnd) : indent(el.value, el.selectionStart, el.selectionEnd);
      setSource(edit.value);
      requestAnimationFrame(() => el.setSelectionRange(edit.start, edit.end));
    } else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 's') {
      e.preventDefault();
      void save();
    }
  };

  return (
    <dialog
      ref={dialog}
      className="sheet wide"
      aria-labelledby="script-title"
      onClose={onClose}
      onCancel={(e) => {
        // Escape with unsaved changes asks first, like the Close button.
        if (dirty && !sure) {
          e.preventDefault();
          close();
        }
      }}
    >
      <div className="grid gap-3 p-5">
        <div className="flex flex-wrap items-baseline justify-between gap-3">
          <h2 id="script-title" className="text-title font-semibold">
            {name ?? 'Script'}
          </h2>
          <p className="text-meta text-muted" role="status">
            {report ? (report.ok ? `Works: ${modeLabel(report.mode)}${report.sound ? ', follows the sound' : ''}` : 'Not working yet') : 'Checking…'}
            {dirty ? ' · unsaved changes' : ''}
          </p>
        </div>

        <div className="flex border border-hairline bg-raised" style={{ height: '24rem' }}>
          <pre
            ref={gutter}
            aria-hidden
            className="m-0 select-none overflow-hidden px-2 py-2 text-right font-mono text-[13px] text-muted"
            style={{ lineHeight: `${LINE_HEIGHT}px`, minWidth: '3rem' }}
          >
            {numbers.map((n) => (
              <span key={n} className={n === errorLine ? 'font-semibold text-fault' : ''}>
                {n}
                {'\n'}
              </span>
            ))}
          </pre>
          <textarea
            ref={area}
            aria-label={`Source of ${name ?? 'the script'}`}
            className="min-w-0 flex-1 resize-none border-0 bg-transparent px-2 py-2 font-mono text-[13px] text-text outline-none"
            style={{ lineHeight: `${LINE_HEIGHT}px`, tabSize: 2 }}
            value={loading ? 'Loading…' : source}
            disabled={loading}
            wrap="off"
            spellCheck={false}
            onChange={(e) => setSource(e.currentTarget.value)}
            onKeyDown={onKeyDown}
            onScroll={(e) => {
              if (gutter.current) gutter.current.scrollTop = e.currentTarget.scrollTop;
            }}
          />
        </div>

        {report?.error && (
          <p role="alert" className="border-l-2 border-fault pl-3 text-fault">
            {report.error.line !== null ? (
              <button type="button" className="mr-2 bg-transparent p-0 font-medium underline" onClick={() => goToLine(report.error?.line ?? 1)}>
                Line {report.error.line}
                {report.error.column !== null ? `, column ${report.error.column}` : ''}
              </button>
            ) : null}
            {report.error.message}
            <span className="block text-meta text-muted">The lights keep running the last version that worked.</span>
          </p>
        )}
        {report && report.param_problems.length > 0 && (
          <ul className="m-0 list-none border-l-2 border-hairline pl-3 text-meta text-muted">
            {report.param_problems.map((p) => (
              <li key={p}>{p}</li>
            ))}
          </ul>
        )}
        {report?.ok && report.params.length > 0 && (
          <p className="text-meta text-muted">Settings: {report.params.map((p) => p.label).join(', ')}.</p>
        )}

        <details>
          <summary className="cursor-pointer text-muted">What you can write</summary>
          <pre className="mt-2 max-h-56 overflow-auto border border-hairline bg-raised p-3 font-mono text-[12px] leading-5 text-muted">{REFERENCE}</pre>
        </details>

        <div className="flex flex-wrap items-center gap-2">
          <button type="button" className="btn btn-primary" disabled={busy || loading || !dirty} onClick={() => void save()}>
            {busy ? 'Saving…' : 'Save'}
          </button>
          <button
            type="button"
            className="btn"
            disabled={busy || loading || name === null}
            onClick={() => {
              if (name === null) return;
              void (async () => {
                if (dirty) await save();
                onUse(name);
              })();
            }}
          >
            {dirty ? 'Save and use in the picked layer' : 'Use in the picked layer'}
          </button>
          <button type="button" className="btn btn-quiet" onClick={close}>
            {sure ? 'Close and lose the changes?' : 'Close'}
          </button>
          <span className="text-meta text-muted">Ctrl+S saves. Tab indents.</span>
        </div>
      </div>
    </dialog>
  );
}
