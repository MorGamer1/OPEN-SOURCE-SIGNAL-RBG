import { useEffect, useRef, useState, type FormEvent } from 'react';
import { describeError, useToast } from '../state/toasts';
import { PanelTitle } from './ui';

export interface SavedItem {
  name: string;
  /** A few words about what is saved, shown beside the name. */
  detail: string;
}

interface Props {
  /** Heading, and the word used in messages ("preset", "layout"). */
  title: string;
  noun: string;
  items: SavedItem[];
  /** One line under the heading that says what is saved. */
  hint: string;
  onSave: (name: string) => Promise<void>;
  onApply: (name: string) => Promise<void>;
  onDelete: (name: string) => Promise<void>;
}

/**
 * A list of saved things you can apply, with a box to save the current state under a name.
 * Used for presets (looks) and layouts (arrangements). Deleting asks twice, like removing a connection.
 */
export function SavedList({ title, noun, items, hint, onSave, onApply, onDelete }: Props) {
  const toast = useToast();
  const [name, setName] = useState('');
  const [confirming, setConfirming] = useState<string | null>(null);
  const reset = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  useEffect(() => () => clearTimeout(reset.current), []);
  const id = `saved-${noun}`;

  const attempt = (work: () => Promise<void>) => {
    work().catch((e: unknown) => toast(describeError(e)));
  };

  const save = (e: FormEvent) => {
    e.preventDefault();
    const wanted = name.trim();
    if (wanted === '') return;
    attempt(async () => {
      await onSave(wanted);
      setName('');
    });
  };

  const remove = (item: string) => {
    if (confirming !== item) {
      setConfirming(item);
      clearTimeout(reset.current);
      reset.current = setTimeout(() => setConfirming(null), 4000);
      return;
    }
    clearTimeout(reset.current);
    setConfirming(null);
    attempt(() => onDelete(item));
  };

  return (
    <section aria-labelledby={id} className="pb-4">
      <PanelTitle id={id}>{title}</PanelTitle>
      <p className="px-4 pb-2 text-meta text-muted">{hint}</p>
      {items.length === 0 && <p className="px-4 pb-2 text-muted">Nothing saved yet.</p>}
      <ul className="m-0 list-none p-0">
        {items.map((item) => (
          <li key={item.name} className="flex items-center gap-2 px-4 py-1 hover:bg-hover">
            <button
              type="button"
              className="min-w-0 flex-1 truncate bg-transparent p-0 text-left"
              title={`Apply this ${noun}`}
              aria-label={`Apply ${noun} ${item.name}`}
              onClick={() => attempt(() => onApply(item.name))}
            >
              <span className="block truncate font-medium">{item.name}</span>
              <span className="block truncate text-meta text-muted">{item.detail}</span>
            </button>
            <button
              type="button"
              className={`btn btn-quiet ${confirming === item.name ? '!text-fault' : ''}`}
              aria-label={`Delete ${noun} ${item.name}`}
              onClick={() => remove(item.name)}
            >
              {confirming === item.name ? 'Confirm delete' : 'Delete'}
            </button>
          </li>
        ))}
      </ul>
      <form onSubmit={save} className="flex gap-2 px-4 pt-2">
        <input
          className="field"
          value={name}
          maxLength={40}
          placeholder={`Name this ${noun}`}
          aria-label={`Name for the new ${noun}`}
          autoComplete="off"
          spellCheck={false}
          onChange={(e) => setName(e.currentTarget.value)}
        />
        <button type="submit" className="btn" disabled={name.trim() === ''}>
          Save
        </button>
      </form>
    </section>
  );
}
