// How intake hands a sorted pile to the QR view: call offerDrop, then open the view.
import type { ImportUndoResult } from '../../lib/ipc';

export interface QrDrop {
  /** The codes this one drop added, already filed by the core. */
  sha256s: string[];
  /** The import ids of every imported file in the drop, for undo_import. */
  ids?: number[];
  /** Papers in the same drop that went to Inbox. */
  papers?: number;
  /** Files left out of the same drop. */
  notAdded?: number;
  /** Files already in the Vault from the same drop. */
  duplicates?: number;
  /** Takes back the whole drop. */
  undo: () => Promise<ImportUndoResult | void>;
}

let pending: QrDrop | null = null;
const listeners = new Set<() => void>();
const set = (drop: QrDrop | null) => {
  pending = drop;
  listeners.forEach((listener) => listener());
};

export const offerDrop = (drop: QrDrop) => set(drop);
export const clearDrop = () => set(null);
export const pendingDrop = () => pending;
export const subscribeDrop = (listener: () => void) => {
  listeners.add(listener);
  return () => void listeners.delete(listener);
};
