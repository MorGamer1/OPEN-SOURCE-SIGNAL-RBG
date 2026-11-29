import { useEffect, useRef, useState, type FormEvent } from 'react';
import { api } from '../api/client';
import { BACKEND_ID } from '../lib/format';
import { describeError } from '../state/toasts';
import { Field, Lamp } from './ui';

export type ConnectionKind = 'openrgb' | 'sim';

interface Props {
  /** `null` keeps the dialog closed. */
  kind: ConnectionKind | null;
  onClose: () => void;
}

export function ConnectionDialog({ kind, onClose }: Props) {
  const ref = useRef<HTMLDialogElement>(null);
  const [choice, setChoice] = useState<ConnectionKind>('openrgb');
  const [name, setName] = useState('');
  const [host, setHost] = useState('127.0.0.1');
  const [port, setPort] = useState('6742');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    const dialog = ref.current;
    if (!dialog) return;
    if (kind) {
      setChoice(kind);
      setError(null);
      if (!dialog.open) dialog.showModal();
    } else if (dialog.open) {
      dialog.close();
    }
  }, [kind]);

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    setError(null);
    const id = name.trim();
    if (id && !BACKEND_ID.test(id)) {
      setError('Use lowercase letters, numbers, "-" and "_" for the name, starting with a letter or number (32 characters at most).');
      return;
    }
    let body: Parameters<typeof api.addBackend>[0];
    if (choice === 'sim') {
      body = { kind: 'sim', id: id || undefined };
    } else {
      const portNumber = Number(port);
      if (!Number.isInteger(portNumber) || portNumber < 1 || portNumber > 65535) {
        setError('The port is a number between 1 and 65535. OpenRGB uses 6742 unless you changed it.');
        return;
      }
      body = { kind: 'openrgb', id: id || undefined, host: host.trim() || undefined, port: portNumber };
    }
    setBusy(true);
    try {
      await api.addBackend(body);
      setName('');
      onClose();
    } catch (err) {
      setError(describeError(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <dialog ref={ref} className="sheet" aria-labelledby="connection-title" onClose={onClose} onClick={(e) => e.target === ref.current && onClose()}>
      <form onSubmit={submit} className="grid gap-4 p-5">
        <h2 id="connection-title" className="text-title font-semibold">
          Add a connection
        </h2>

        <fieldset className="m-0 grid gap-2 border-0 p-0">
          <legend className="sr-only">Kind of connection</legend>
          <Choice checked={choice === 'openrgb'} onSelect={() => setChoice('openrgb')} title="OpenRGB server" text="Controls the hardware OpenRGB supports. It can run on this PC or on another one." />
          <Choice checked={choice === 'sim'} onSelect={() => setChoice('sim')} title="Virtual devices" text="A keyboard, strip, fans and mouse that exist only on screen, to try effects and layouts." />
        </fieldset>

        {choice === 'openrgb' && (
          <>
            <div className="grid grid-cols-[1fr_6rem] gap-3">
              <Field label="Host">{(id) => <input id={id} className="field" value={host} onChange={(e) => setHost(e.currentTarget.value)} spellCheck={false} autoComplete="off" />}</Field>
              <Field label="Port">{(id) => <input id={id} className="field" inputMode="numeric" value={port} onChange={(e) => setPort(e.currentTarget.value)} />}</Field>
            </div>
            <p className="-mt-2 text-meta text-muted">OpenRGB has to be running with its SDK Server started.</p>
          </>
        )}

        <Field label="Name (optional)">
          {(id) => <input id={id} className="field" value={name} placeholder={choice === 'sim' ? 'sim' : 'openrgb'} onChange={(e) => setName(e.currentTarget.value)} spellCheck={false} autoComplete="off" />}
        </Field>

        {error && (
          <p role="alert" className="border-l-2 border-fault pl-3 text-fault">
            {error}
          </p>
        )}

        <div className="flex justify-end gap-2">
          <button type="button" className="btn" onClick={onClose}>
            Cancel
          </button>
          <button type="submit" className="btn btn-primary" disabled={busy}>
            {busy ? 'Adding…' : 'Add connection'}
          </button>
        </div>
      </form>
    </dialog>
  );
}

function Choice({ checked, onSelect, title, text }: { checked: boolean; onSelect: () => void; title: string; text: string }) {
  return (
    <label
      className={`flex cursor-pointer items-start gap-3 border px-3 py-2.5 has-[:focus-visible]:outline-2 has-[:focus-visible]:outline-offset-2 has-[:focus-visible]:outline-lit ${
        checked ? 'border-lit bg-raised' : 'border-hairline hover:border-faint'
      }`}
    >
      <input type="radio" name="connection-kind" className="sr-only" checked={checked} onChange={onSelect} />
      <span className="mt-[3px]">
        <Lamp state={checked ? 'lit' : 'ring'} size={10} />
      </span>
      <span>
        <span className="block font-medium">{title}</span>
        <span className="block text-meta text-muted">{text}</span>
      </span>
    </label>
  );
}
