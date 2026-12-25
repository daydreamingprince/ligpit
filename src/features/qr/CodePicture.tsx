import { useEffect, useRef, useState } from 'react';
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
}

/** The original picture on a canvas. It is never redrawn or retouched, only scaled or cut. */
export function CodePicture({ store, sha256, maxPx, crop, className, lazy }: Props) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const [state, setState] = useState<'loading' | 'drawn' | 'none' | 'sealed'>('loading');
  const { x, y, width, height } = crop ?? { x: 0, y: 0, width: 1, height: 1 };
  const cut = !!crop;

  useEffect(() => {
    let live = true;
    setState('loading');
    // A whole page is drawn only once it is known to hold no sign-in code beside its other codes.
    const read = async () => {
      if (cut) return store.picture(sha256, maxPx);
      const held = await store.open(sha256);
      // A picture that has since left the screen is not read.
      if (!live || held === 'failed') return null;
      if (held.codes.length > 1 && held.codes.some((code) => code.kind === 'sign_in_code')) return 'sealed' as const;
      return store.picture(sha256, maxPx);
    };
    const load = () => void read().then((bitmap) => {
      const target = canvas.current;
      if (!live || !target) return;
      if (bitmap === 'sealed') {
        setState('sealed');
        return;
      }
      if (!bitmap) {
        setState('none');
        return;
      }
      const w = Math.round(width * bitmap.width);
      const h = Math.round(height * bitmap.height);
      // A code cut from a larger page keeps a white margin, which scanners need.
      const pad = cut ? Math.round(Math.max(w, h) * 0.08) : 0;
      target.width = w + pad * 2;
      target.height = h + pad * 2;
      const context = target.getContext('2d');
      if (context) {
        context.fillStyle = '#fff';
        context.fillRect(0, 0, target.width, target.height);
        context.imageSmoothingEnabled = false;
        context.drawImage(bitmap, Math.round(x * bitmap.width), Math.round(y * bitmap.height), w, h, pad, pad, w, h);
      }
      setState('drawn');
    });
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
    };
  }, [store, sha256, maxPx, x, y, width, height, cut, lazy]);

  return (
    <span className={`qr-pic ${className ?? ''}`} data-drawn={state === 'drawn'} aria-hidden={state === 'none' || state === 'sealed' ? undefined : true}>
      <canvas ref={canvas} hidden={state === 'sealed'} />
      {state === 'sealed' && <span className="qr-seal">Sealed</span>}
      {state === 'none' && <span className="qr-nopic">No picture</span>}
    </span>
  );
}
