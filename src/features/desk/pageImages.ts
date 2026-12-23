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
const cache = new Map<string, Promise<PageResult>>();
const ready = new Map<string, PageResult>();
const queue: (() => void)[] = [];
let running = 0;

function pump() {
  while (running < MAX_AT_ONCE && queue.length) {
    running += 1;
    queue.shift()!();
  }
}

export function loadPage(key: string, id: number, maxPx: number, first = false, page = 0): Promise<PageResult> {
  const cacheKey = `${key}@${maxPx}`;
  const hit = cache.get(cacheKey);
  if (hit) return hit;
  const promise = new Promise<PageResult>((resolve) => {
    const job = () => {
      getPageImage(id, page, maxPx)
        .then(async (bytes) => ({
          bitmap: await createImageBitmap(new Blob([bytes], { type: 'image/png' })),
          code: null,
        }))
        .catch((error: unknown) => {
          // Only pictures are kept: the file may be back, or free, the next time it is asked for.
          if (cache.get(cacheKey) === promise) cache.delete(cacheKey);
          return { bitmap: null, code: errorCode(error) };
        })
        .then((result) => {
          running -= 1;
          // Pushed out while it waited: nothing would ever let go of it again.
          if (result.bitmap && cache.get(cacheKey) === promise) ready.set(cacheKey, result);
          resolve(result);
          pump();
        });
    };
    if (first) queue.unshift(job);
    else queue.push(job);
  });
  cache.set(cacheKey, promise);
  const large = maxPx > 500;
  const alike = [...cache.keys()].filter((k) => Number(k.slice(k.lastIndexOf('@') + 1)) > 500 === large);
  if (alike.length > (large ? KEPT.large : KEPT.small)) {
    cache.delete(alike[0]!);
    ready.delete(alike[0]!);
  }
  pump();
  return promise;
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
