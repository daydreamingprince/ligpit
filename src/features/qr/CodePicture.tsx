import { useEffect, useRef, useState } from 'react';
import { qrErrorMessage } from './errors';
import type { QrStore } from './qrStore';
import type { QrBox } from './types';

interface Props {
  store: QrStore;
  sha256: string;
  maxPx: number;
  /** Cut out one code, with white around it. The whole page is shown without this. */
  crop?: QrBox;
  className?: string;
  /** Read only once it comes near the screen: a long list must not read every picture. */
  lazy?: boolean;
  /**
   * True when any sign-in code is on the picture, false when known safe, null
   * when an older record has no flag yet and the picture has not been read.
   */
  sealed?: boolean | null;
  /** Add a white edge around the whole picture, for showing a code to scan. */
  edge?: boolean;
}

/** The original picture on a canvas. It is never redrawn or retouched, only scaled or cut. */
export function CodePicture({ store, sha256, maxPx, crop, className, lazy, sealed = false, edge = false }: Props) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const [state, setState] = useState<'loading' | 'drawn' | 'none' | 'sealed' | 'failed'>(
    !crop && sealed !== false ? 'sealed' : 'loading',
  );
  const [error, setError] = useState<string | null>(null);
  const { x, y, width, height } = crop ?? { x: 0, y: 0, width: 1, height: 1 };
  const cut = !!crop;

  useEffect(() => {
    let live = true;
    setError(null);
    if (!cut && sealed !== false) {
      setState('sealed');
      // An older record is covered until its picture has been read once.
      if (sealed === null) void store.open(sha256);
      return () => {
        live = false;
      };
    }
    setState('loading');
    let held = false;
    const load = () => {
      if (held) return;
      held = true;
      void store.picture(sha256, maxPx).then(
        (bitmap) => {
          const target = canvas.current;
          if (!live || !target) return;
          if (!bitmap) {
            setState('none');
            return;
          }
          const w = Math.round(width * bitmap.width);
          const h = Math.round(height * bitmap.height);
          // A code cut from a larger page, or shown to scan, keeps a white edge.
          const pad = cut || edge ? Math.round(Math.max(w, h) * 0.08) : 0;
          target.width = w + pad * 2;
          target.height = h + pad * 2;
          const context = target.getContext('2d');
          if (context) {
            context.fillStyle = '#fff';
            context.fillRect(0, 0, target.width, target.height);
            context.imageSmoothingEnabled = false;
            context.drawImage(
              bitmap,
              Math.round(x * bitmap.width),
              Math.round(y * bitmap.height),
              w,
              h,
              pad,
              pad,
              w,
              h,
            );
            setState('drawn');
          } else {
            setState('none');
          }
        },
        (failure: unknown) => {
          if (!live) return;
          setError(qrErrorMessage(failure, 'Ligpit couldn’t open this picture.'));
          setState('failed');
        },
      );
    };
    let watch: IntersectionObserver | undefined;
    if (lazy && typeof IntersectionObserver !== 'undefined') {
      watch = new IntersectionObserver(
        (entries) => {
          if (!entries.some((entry) => entry.isIntersecting)) return;
          watch?.disconnect();
          load();
        },
        { rootMargin: '200px' },
      );
      watch.observe(canvas.current!.parentElement!);
    } else load();
    return () => {
      live = false;
      watch?.disconnect();
      if (held) store.release(sha256, maxPx);
    };
  }, [store, sha256, maxPx, x, y, width, height, cut, lazy, sealed, edge]);

  return (
    <span className={`qr-pic ${className ?? ''}`} data-drawn={state === 'drawn'} aria-hidden={state === 'drawn' ? true : undefined}>
      <canvas ref={canvas} hidden={state === 'sealed' || state === 'failed'} />
      {state === 'sealed' && <span className="qr-seal">Sealed</span>}
      {state === 'none' && <span className="qr-nopic">No picture</span>}
      {state === 'failed' && (
        <span className="qr-nopic qr-pic-error" role="status">
          {error ?? 'Ligpit couldn’t open this picture.'}
        </span>
      )}
    </span>
  );
}
