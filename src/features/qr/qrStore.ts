import { useSyncExternalStore } from 'react';
import { qrImage, qrList, qrNotCode, qrOpen, qrSetLabels } from '../../lib/ipc';
import { qrErrorMessage } from './errors';
import type { QrKind, QrOpened, QrRecord } from './types';

export interface QrState {
  status: 'loading' | 'ready' | 'failed';
  records: QrRecord[];
  /** Plain words for a list failure, shown in place of the list. */
  error: string | null;
  /** What each picture holds, once read. `'failed'` when it could not be opened. */
  opened: Record<string, QrOpened | 'failed'>;
  openErrors: Record<string, string>;
}

interface PictureEntry {
  users: number;
  bitmap: ImageBitmap | null;
  promise: Promise<ImageBitmap | null>;
}

/** Pictures are kept only while a component uses them; nothing is written anywhere. */
export function createQrStore() {
  let state: QrState = { status: 'loading', records: [], error: null, opened: {}, openErrors: {} };
  let loaded = false;
  const listeners = new Set<() => void>();
  const set = (patch: Partial<QrState>) => {
    state = { ...state, ...patch };
    listeners.forEach((listener) => listener());
  };
  const pictures = new Map<string, PictureEntry>();
  const reading = new Map<string, Promise<QrOpened | 'failed'>>();

  // Only the newest list is shown: an older one can arrive after it.
  let turn = 0;
  let listing = 0;
  let newest: Promise<void> = Promise.resolve();

  const keyOf = (sha256: string, maxPx: number) => `${sha256}@${maxPx}`;

  return {
    getState: () => state,
    subscribe: (listener: () => void) => {
      listeners.add(listener);
      return () => void listeners.delete(listener);
    },
    load(): Promise<void> {
      if (!loaded) set({ status: 'loading', error: null });
      const mine = ++turn;
      listing += 1;
      const reading = qrList()
        .then(
          (records) => {
            if (mine !== turn) return;
            loaded = true;
            set({ status: 'ready', records, error: null });
          },
          (error: unknown) => {
            if (mine !== turn) return;
            loaded = false;
            set({
              status: 'failed',
              error: qrErrorMessage(error, 'Ligpit couldn’t read your codes. Your files are unchanged.'),
            });
          },
        )
        .finally(() => (listing -= 1));
      newest = reading.then(() => {});
      return newest;
    },
    /** Reads the list and answers once the newest one is shown, for a caller that looks in it next. */
    async read() {
      void this.load();
      for (let seen: Promise<void> | null = null; seen !== newest; ) await (seen = newest);
    },
    open(sha256: string): Promise<QrOpened | 'failed'> {
      let job = reading.get(sha256);
      if (!job) {
        job = qrOpen(sha256).then(
          (result) => {
            set({
              opened: { ...state.opened, [sha256]: result },
              openErrors: Object.fromEntries(Object.entries(state.openErrors).filter(([key]) => key !== sha256)),
            });
            return result;
          },
          (error: unknown) => {
            reading.delete(sha256);
            const message = qrErrorMessage(error, 'Ligpit couldn’t open this picture.');
            set({
              opened: { ...state.opened, [sha256]: 'failed' },
              openErrors: { ...state.openErrors, [sha256]: message },
            });
            return 'failed' as const;
          },
        );
        reading.set(sha256, job);
      }
      return job;
    },
    /**
     * Takes a reference to a picture bitmap. The caller must call `release`
     * with the same size when it is done, so bitmaps do not stay in memory.
     */
    picture(sha256: string, maxPx: number): Promise<ImageBitmap | null> {
      const key = keyOf(sha256, maxPx);
      let entry = pictures.get(key);
      if (!entry) {
        const next: PictureEntry = {
          users: 0,
          bitmap: null,
          promise: Promise.resolve(null),
        };
        next.promise = qrImage(sha256, maxPx)
          .then((bytes) => createImageBitmap(new Blob([bytes], { type: 'image/png' })))
          .then(
            (bitmap) => {
              if (pictures.get(key) !== next || next.users <= 0) {
                try {
                  bitmap.close();
                } catch {
                  // A browser without close on a bitmap releases it with the reference.
                }
                return null;
              }
              next.bitmap = bitmap;
              return bitmap;
            },
            (error: unknown) => {
              if (pictures.get(key) === next) pictures.delete(key);
              throw new Error(qrErrorMessage(error, 'Ligpit couldn’t open this picture.'));
            },
          );
        pictures.set(key, next);
        entry = next;
      }
      entry.users += 1;
      return entry.promise;
    },
    release(sha256: string, maxPx: number) {
      const key = keyOf(sha256, maxPx);
      const entry = pictures.get(key);
      if (!entry) return;
      entry.users = Math.max(0, entry.users - 1);
      if (entry.users === 0) {
        pictures.delete(key);
        const bitmap = entry.bitmap;
        entry.bitmap = null;
        if (bitmap) {
          try {
            bitmap.close();
          } catch {
            // Already closed or not supported.
          }
        }
      }
    },
    /** Lets go of every picture when the QR screen closes. */
    close() {
      for (const entry of pictures.values()) {
        if (entry.bitmap) {
          try {
            entry.bitmap.close();
          } catch {
            // Already closed or not supported.
          }
          entry.bitmap = null;
        }
        entry.users = 0;
      }
      pictures.clear();
      reading.clear();
      loaded = false;
    },
    async save(sha256: string, kind: QrKind, person: string, app: string) {
      const saved = await qrSetLabels(sha256, kind, person.trim() || null, app.trim() || null);
      set({ records: state.records.map((record) => (record.sha256 === sha256 ? saved : record)) });
      // A list asked for before the save would bring the old name back: ask again.
      if (listing) void this.load();
      return saved;
    },
    async notCode(id: number, sha256: string) {
      const file = await qrNotCode(id);
      const opened = { ...state.opened };
      delete opened[sha256];
      const openErrors = { ...state.openErrors };
      delete openErrors[sha256];
      reading.delete(sha256);
      set({
        records: state.records.filter((record) => record.sha256 !== sha256),
        opened,
        openErrors,
      });
      if (listing) void this.load();
      return file;
    },
  };
}

export type QrStore = ReturnType<typeof createQrStore>;
export const useQr = (store: QrStore) => useSyncExternalStore(store.subscribe, store.getState);
