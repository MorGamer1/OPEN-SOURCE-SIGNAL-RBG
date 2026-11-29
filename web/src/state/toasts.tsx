import { createContext, useCallback, useContext, useMemo, useRef, useState, type ReactNode } from 'react';

interface Toast {
  id: number;
  message: string;
}

type Notify = (message: string) => void;

const ToastContext = createContext<Notify>(() => undefined);

export function useToast(): Notify {
  return useContext(ToastContext);
}

/** Errors that happen away from the control that caused them, e.g. a drag that the daemon refused. */
export function ToastProvider({ children }: { children: ReactNode }) {
  const [toasts, setToasts] = useState<Toast[]>([]);
  const next = useRef(1);

  const notify = useCallback<Notify>((message) => {
    const id = next.current++;
    // The same message twice in a row is one problem, not two.
    setToasts((list) => (list.at(-1)?.message === message ? list : [...list.slice(-2), { id, message }]));
    setTimeout(() => setToasts((list) => list.filter((t) => t.id !== id)), 6000);
  }, []);

  const value = useMemo(() => notify, [notify]);
  return (
    <ToastContext.Provider value={value}>
      {children}
      <div
        role="status"
        aria-live="polite"
        className="pointer-events-none fixed bottom-4 left-4 z-50 flex max-w-[min(26rem,calc(100vw-2rem))] flex-col gap-2"
      >
        {toasts.map((t) => (
          <div key={t.id} className="pointer-events-auto flex items-start gap-3 border border-hairline bg-raised px-3 py-2 text-ui shadow-lg">
            <span aria-hidden className="lamp lamp-fault mt-[5px]" style={{ ['--lamp' as string]: '9px' }} />
            <span>{t.message}</span>
            <button type="button" className="btn btn-quiet ml-auto -mr-1" onClick={() => setToasts((l) => l.filter((x) => x.id !== t.id))}>
              Dismiss
            </button>
          </div>
        ))}
      </div>
    </ToastContext.Provider>
  );
}

/** Message for a failed call, in the interface's voice. */
export function describeError(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}
