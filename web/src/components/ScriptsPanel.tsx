import { useEffect, useRef, useState, type FormEvent } from 'react';
import { api } from '../api/client';
import type { ScriptExample, ScriptInfo } from '../api/types';
import { uniqueName } from '../lib/pictures';
import { EMPTY_SCRIPT, modeLabel } from '../lib/scripts';
import { describeError, useToast } from '../state/toasts';
import { Lamp, PanelTitle } from './ui';

/**
 * Your own effects, written in code. Each script is a list entry you can edit, use in the picked
 * layer, or delete; New script starts from nothing or from one of the examples.
 */
export function ScriptsPanel({ scripts, onEdit, onUse }: { scripts: ScriptInfo[]; onEdit: (name: string) => void; onUse: (name: string) => void }) {
  const toast = useToast();
  const [examples, setExamples] = useState<ScriptExample[]>([]);
  const [name, setName] = useState('');
  const [from, setFrom] = useState(-1); // -1: nothing, otherwise an example
  const [busy, setBusy] = useState(false);
  const [confirming, setConfirming] = useState<string | null>(null);
  const reset = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);

  useEffect(() => {
    api.scriptExamples().then(setExamples).catch(() => undefined);
    return () => clearTimeout(reset.current);
  }, []);

  const create = (e: FormEvent) => {
    e.preventDefault();
    const example = examples[from];
    const base = name.trim() || example?.name || 'My effect';
    const chosen = uniqueName(base.slice(0, 40), scripts.map((s) => s.name));
    setBusy(true);
    api
      .putScript(chosen, example?.source ?? EMPTY_SCRIPT)
      .then(() => {
        setName('');
        onEdit(chosen);
      })
      .catch((err: unknown) => toast(describeError(err)))
      .finally(() => setBusy(false));
  };

  const remove = (script: string) => {
    if (confirming !== script) {
      setConfirming(script);
      clearTimeout(reset.current);
      reset.current = setTimeout(() => setConfirming(null), 4000);
      return;
    }
    clearTimeout(reset.current);
    setConfirming(null);
    api.deleteScript(script).catch((err: unknown) => toast(describeError(err)));
  };

  return (
    <section aria-labelledby="scripts-title" className="border-b border-hairline pb-4">
      <PanelTitle id="scripts-title">Scripts</PanelTitle>
      <p className="px-4 pb-2 text-meta text-muted">Make your own effects in code: shapes, maths and the sound. Start from an example.</p>
      {scripts.length === 0 && <p className="px-4 pb-2 text-muted">No scripts yet.</p>}
      <ul aria-label="Scripts" className="m-0 list-none p-0">
        {scripts.map((s) => (
          <li key={s.name} className="grid gap-1 px-4 py-1.5 hover:bg-hover">
            <div className="flex items-center gap-2">
              <Lamp state={s.problem ? 'fault' : 'ring'} size={9} />
              <button type="button" className="min-w-0 flex-1 truncate bg-transparent p-0 text-left font-medium" title="Edit this script" aria-label={`Edit script ${s.name}`} onClick={() => onEdit(s.name)}>
                {s.name}
              </button>
              <span className="text-meta text-muted">
                {modeLabel(s.mode)}
                {s.sound ? ' ♪' : ''}
              </span>
            </div>
            {s.problem && <p className="text-meta text-fault">{s.problem}</p>}
            <div className="flex gap-2">
              <button type="button" className="btn btn-quiet" aria-label={`Use script ${s.name} in the picked layer`} onClick={() => onUse(s.name)}>
                Use
              </button>
              <button type="button" className={`btn btn-quiet ${confirming === s.name ? '!text-fault' : ''}`} aria-label={`Delete script ${s.name}`} onClick={() => remove(s.name)}>
                {confirming === s.name ? 'Confirm delete' : 'Delete'}
              </button>
            </div>
          </li>
        ))}
      </ul>
      <form onSubmit={create} className="grid gap-2 px-4 pt-2">
        <input className="field" value={name} maxLength={40} placeholder="Name the new script" aria-label="Name for the new script" autoComplete="off" spellCheck={false} onChange={(e) => setName(e.currentTarget.value)} />
        <select className="field" aria-label="Start the new script from" value={from} onChange={(e) => setFrom(Number(e.currentTarget.value))}>
          <option value={-1}>Start from an empty script</option>
          {examples.map((x, i) => (
            <option key={x.name} value={i} title={x.description}>
              Example: {x.name}
            </option>
          ))}
        </select>
        {examples[from] && <p className="text-meta text-muted">{examples[from]?.description}</p>}
        <button type="submit" className="btn" disabled={busy}>
          New script
        </button>
      </form>
    </section>
  );
}
