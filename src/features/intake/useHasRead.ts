import type { OcrProgress } from '../../lib/ipc';

const readers = new WeakSet<object>();

/**
 * True once any reading has finished since the window opened. From then on the text reader
 * is ready, so a slow page is not put down to getting it ready.
 */
export function useHasRead(session: object, progress: OcrProgress | null): boolean {
  if (progress && progress.completed > 0) readers.add(session);
  return readers.has(session);
}
