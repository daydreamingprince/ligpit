import { useSyncExternalStore } from 'react';
import { qrImage, qrList, qrOpen, qrSetLabels } from '../../lib/ipc';
import type { QrKind, QrOpened, QrRecord } from './types';

export interface QrState {
  status: 'loading' | 'ready' | 'failed';
  records: QrRecord[];
  /** What each picture holds, once read. `'failed'` when it could not be opened. */
  opened: Record<string, QrOpened | 'failed'>;
}

/** Pictures are kept only while the view is open; nothing is written anywhere. */
export function createQrStore() {
  let state: QrState = { status: 'loading', records: [], opened: {} };
  const listeners = new Set<() => void>();
  const set = (patch: Partial<QrState>) => {
    state = { ...state, ...patch };
    listeners.forEach((listener) => listener());
  };
  const pictures = new Map<string, Promise<ImageBitmap | null>>();
  const reading = new Map<string, Promise<QrOpened | 'failed'>>();

  return {
    getState: () => state,
    subscribe: (listener: () => void) => {
      listeners.add(listener);
      return () => void listeners.delete(listener);
    },
    async load() {
      set({ status: 'loading' });
      try {
        set({ status: 'ready', records: await qrList() });
      } catch {
        set({ status: 'failed' });
      }
    },
    open(sha256: string): Promise<QrOpened | 'failed'> {
      let job = reading.get(sha256);
      if (!job) {
        job = qrOpen(sha256)
          .catch(() => 'failed' as const)
          .then((result) => {
            if (result === 'failed') reading.delete(sha256);
            set({ opened: { ...state.opened, [sha256]: result } });
            return result;
          });
        reading.set(sha256, job);
      }
      return job;
    },
    picture(sha256: string, maxPx: number): Promise<ImageBitmap | null> {
      const key = `${sha256}@${maxPx}`;
      let job = pictures.get(key);
      if (!job) {
        job = qrImage(sha256, maxPx)
          .then((bytes) => createImageBitmap(new Blob([bytes], { type: 'image/png' })))
          .catch(() => {
            pictures.delete(key);
            return null;
          });
        pictures.set(key, job);
      }
      return job;
    },
    async save(sha256: string, kind: QrKind, person: string, app: string) {
      const saved = await qrSetLabels(sha256, kind, person.trim() || null, app.trim() || null);
      set({ records: state.records.map((record) => (record.sha256 === sha256 ? saved : record)) });
    },
  };
}

export type QrStore = ReturnType<typeof createQrStore>;
export const useQr = (store: QrStore) => useSyncExternalStore(store.subscribe, store.getState);
