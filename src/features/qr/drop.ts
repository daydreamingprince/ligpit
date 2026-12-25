// How intake hands a sorted pile to the QR view: call offerDrop, then open the view.

export interface QrDrop {
  /** The codes this one drop added, already filed by the core. */
  sha256s: string[];
  /** Takes back the whole drop. */
  undo: () => Promise<void>;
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
