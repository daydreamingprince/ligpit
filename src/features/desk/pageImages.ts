// Page pictures: PNG bytes over IPC, decoded once, drawn on canvas.
import { errorCode, getPageImage } from '../../lib/ipc';

export interface PageResult {
  bitmap: ImageBitmap | null;
  /** Why there is no picture: an ipc error code. */
  code: string | null;
}

const MAX_AT_ONCE = 3;
// Desk-sized pictures are a few megabytes each; thumbnails are small.
const KEPT = { large: 6, small: 90 };

interface Entry {
  promise: Promise<PageResult>;
  /** The job still waiting or running for this entry, if any. */
  job: Job | null;
}

interface Job {
  key: string;
  promise: Promise<PageResult>;
  entry: Entry;
  /** Page views still waiting for this job; a plain load stays pinned forever. */
  viewWaiters: number;
  pinned: boolean;
  run: () => void;
  cancel: () => void;
}

const cache = new Map<string, Entry>();
const ready = new Map<string, PageResult>();
const queue: Job[] = [];
let running = 0;

function pump() {
  while (running < MAX_AT_ONCE && queue.length) {
    running += 1;
    queue.shift()!.run();
  }
}

function dropQueuedJob(job: Job) {
  const index = queue.indexOf(job);
  if (index < 0) return;
  queue.splice(index, 1);
  if (cache.get(job.key)?.promise === job.promise) cache.delete(job.key);
  job.cancel();
}

function askPage(
  key: string,
  id: number,
  maxPx: number,
  first: boolean,
  page: number,
  asView: boolean,
): { promise: Promise<PageResult>; job: Job | null; release?: () => void } {
  const cacheKey = `${key}@${maxPx}`;
  const hit = cache.get(cacheKey);
  if (hit) {
    const waiting = hit.job;
    if (waiting) {
      if (asView) waiting.viewWaiters += 1;
      else waiting.pinned = true;
    }
    return { promise: hit.promise, job: waiting };
  }
  let resolveJob!: (result: PageResult) => void;
  const promise = new Promise<PageResult>((resolve) => {
    resolveJob = resolve;
  });
  let job!: Job;
  const entry: Entry = { promise, job: null };
  const run = () => {
    getPageImage(id, page, maxPx)
      .then(async (bytes) => ({
        bitmap: await createImageBitmap(new Blob([bytes], { type: 'image/png' })),
        code: null,
      }))
      .catch((error: unknown) => {
        // Only pictures are kept: the file may be back, or free, the next time it is asked for.
        if (cache.get(cacheKey)?.promise === promise) cache.delete(cacheKey);
        return { bitmap: null, code: errorCode(error) };
      })
      .then((result) => {
        running -= 1;
        if (entry.job === job) entry.job = null;
        // Pushed out while it waited: nothing would ever let go of it again.
        if (result.bitmap && cache.get(cacheKey)?.promise === promise) ready.set(cacheKey, result);
        resolveJob(result);
        pump();
      });
  };
  job = {
    key: cacheKey,
    promise,
    entry,
    viewWaiters: asView ? 1 : 0,
    pinned: !asView,
    run,
    cancel: () => resolveJob({ bitmap: null, code: null }),
  };
  entry.job = job;
  cache.set(cacheKey, entry);
  if (first) queue.unshift(job);
  else queue.push(job);
  const large = maxPx > 500;
  const alike = [...cache.keys()].filter((k) => Number(k.slice(k.lastIndexOf('@') + 1)) > 500 === large);
  if (alike.length > (large ? KEPT.large : KEPT.small)) {
    cache.delete(alike[0]!);
    ready.delete(alike[0]!);
  }
  pump();
  return { promise, job };
}

/** Asks for a picture with no give-up: a preloaded next page or the preview keeps its job. */
export function loadPage(key: string, id: number, maxPx: number, first = false, page = 0): Promise<PageResult> {
  return askPage(key, id, maxPx, first, page, false).promise;
}

/** Asks for a picture as one view; release gives up only this ask, once, if nobody else waits. */
export function watchPage(
  key: string,
  id: number,
  maxPx: number,
  first = false,
  page = 0,
): { promise: Promise<PageResult>; release: () => void } {
  const ask = askPage(key, id, maxPx, first, page, true);
  let released = false;
  return {
    promise: ask.promise,
    release: () => {
      if (released) return;
      released = true;
      const job = ask.job;
      if (!job || job.viewWaiters <= 0) return;
      job.viewWaiters -= 1;
      if (job.viewWaiters > 0 || job.pinned) return;
      dropQueuedJob(job);
    },
  };
}

/** A picture already decoded, so a paper can be drawn in the same frame it appears. */
export const peekPage = (key: string, maxPx: number) => ready.get(`${key}@${maxPx}`);

/** The largest picture of this page already decoded, whatever size it was asked for. */
export function peekAny(key: string): PageResult | undefined {
  let best: PageResult | undefined;
  for (const [cacheKey, result] of ready) {
    if (cacheKey.startsWith(`${key}@`) && result.bitmap!.width > (best?.bitmap!.width ?? 0)) best = result;
  }
  return best;
}

export const pageKey = (file: { sha256: string; rotatedDeg: number }) => `${file.sha256}:${file.rotatedDeg}`;

export function forgetPages() {
  ready.clear();
  cache.clear();
}
