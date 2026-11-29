import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { api } from '../api/client';
import type { Device, Placement } from '../api/types';
import { samePlacement } from '../lib/geometry';
import { throttle, type Throttled } from '../lib/throttle';
import { describeError, useToast } from './toasts';

const SEND_EVERY_MS = 50;
/** If the daemon never reports the placement we asked for, show its version after this long. */
const GIVE_UP_MS = 1500;

export interface LayoutEditing {
  /** The placement to draw: what the user is doing right now, else what the daemon says. */
  placementOf: (device: Device) => Placement;
  begin: (id: string) => void;
  change: (id: string, placement: Placement) => void;
  end: (id: string) => void;
}

/**
 * Moving a device must feel instant, but the daemon is the source of truth. While a device is
 * being edited its draft placement is drawn and sent at most every 50 ms; when the daemon's
 * state catches up with the draft, the draft goes away.
 */
export function useLayoutEditing(devices: Device[]): LayoutEditing {
  const [drafts, setDrafts] = useState<Record<string, Placement>>({});
  const active = useRef(new Set<string>());
  const senders = useRef(new Map<string, Throttled<[Placement]>>());
  const giveUp = useRef(new Map<string, ReturnType<typeof setTimeout>>());
  const toast = useToast();

  const drop = useCallback((id: string) => {
    setDrafts((d) => {
      if (!(id in d)) return d;
      const { [id]: _gone, ...rest } = d;
      return rest;
    });
  }, []);

  const senderFor = useCallback(
    (id: string) => {
      let sender = senders.current.get(id);
      if (!sender) {
        sender = throttle((p: Placement) => {
          api.patchDevice(id, { x: p.x, y: p.y, scale: p.scale }).catch((e: unknown) => {
            toast(describeError(e));
            drop(id);
          });
        }, SEND_EVERY_MS);
        senders.current.set(id, sender);
      }
      return sender;
    },
    [drop, toast],
  );

  const begin = useCallback((id: string) => {
    active.current.add(id);
    clearTimeout(giveUp.current.get(id));
  }, []);

  const change = useCallback(
    (id: string, placement: Placement) => {
      setDrafts((d) => ({ ...d, [id]: placement }));
      senderFor(id).call(placement);
    },
    [senderFor],
  );

  const end = useCallback(
    (id: string) => {
      senderFor(id).flush();
      active.current.delete(id);
      clearTimeout(giveUp.current.get(id));
      giveUp.current.set(id, setTimeout(() => drop(id), GIVE_UP_MS));
    },
    [senderFor, drop],
  );

  // Drop drafts the daemon has caught up with, and drafts of devices that are gone.
  useEffect(() => {
    setDrafts((current) => {
      let changed = false;
      const next: Record<string, Placement> = {};
      for (const [id, draft] of Object.entries(current)) {
        const device = devices.find((d) => d.id === id);
        if (!device || (!active.current.has(id) && samePlacement(device.placement, draft))) {
          changed = true;
          continue;
        }
        next[id] = draft;
      }
      return changed ? next : current;
    });
  }, [devices]);

  useEffect(() => {
    const timers = giveUp.current;
    const all = senders.current;
    return () => {
      for (const t of timers.values()) clearTimeout(t);
      for (const s of all.values()) s.cancel();
    };
  }, []);

  const placementOf = useCallback((device: Device) => drafts[device.id] ?? device.placement, [drafts]);
  return useMemo(() => ({ placementOf, begin, change, end }), [placementOf, begin, change, end]);
}
