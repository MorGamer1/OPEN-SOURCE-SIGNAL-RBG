import type { ParamSpec, ScriptInfo } from '../api/types';

/** Chooses which script a script layer runs, and opens it in the editor. */
export function ScriptControl({
  spec,
  value,
  scripts,
  onChange,
  onEdit,
}: {
  spec: Extract<ParamSpec, { type: 'script' }>;
  value: string;
  scripts: ScriptInfo[];
  onChange: (name: string) => void;
  onEdit: (name: string) => void;
}) {
  const chosen = scripts.find((s) => s.name === value);
  const id = `script-${spec.property}`;
  return (
    <div className="grid gap-2" title={spec.tooltip}>
      <label htmlFor={id} className="text-muted">
        {spec.label}
      </label>
      <select id={id} className="field" value={value} onChange={(e) => onChange(e.currentTarget.value)}>
        <option value="">{scripts.length === 0 ? 'No scripts yet' : 'Choose a script'}</option>
        {value !== '' && !chosen && <option value={value}>{value} (not found)</option>}
        {scripts.map((s) => (
          <option key={s.name} value={s.name}>
            {s.name}
          </option>
        ))}
      </select>
      {chosen?.problem && (
        <p role="alert" className="text-meta text-fault">
          {chosen.problem}
        </p>
      )}
      {value !== '' && !chosen && <p className="text-meta text-muted">This script is gone. Make one with this name in the Scripts list, or choose another.</p>}
      {chosen && (
        <div>
          <button type="button" className="btn" onClick={() => onEdit(chosen.name)}>
            Edit this script
          </button>
        </div>
      )}
    </div>
  );
}
