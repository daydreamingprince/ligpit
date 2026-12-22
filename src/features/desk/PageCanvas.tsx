import { useLayoutEffect, useRef, useState } from 'react';
import type { FileView } from '../../lib/ipc';
import { Icon } from '../shell/Icon';
import { loadPage, pageKey, peekAny, peekPage, type PageResult } from './pageImages';

interface Props {
  file: FileView;
  maxPx: number;
  /** Largest size the page may take, in CSS pixels. It keeps its own shape inside. */
  width: number;
  height: number;
  /** Jump the loading queue: this is the paper on the desk. */
  first?: boolean;
  /** Show only the top of a tall page: never narrower than this width over height. */
  crop?: number;
  className?: string;
  /** Zero-based page of a PDF. */
  page?: number;
}

const CAPTION: Record<string, string> = {
  needsPassword: 'Locked PDF',
  heicUnavailable: 'HEIC photo',
  tooLarge: 'Too large to show',
};

function fit(ratio: number, width: number, height: number) {
  return width / height > ratio ? { width: height * ratio, height } : { width, height: width / ratio };
}

/** One page of a document on a canvas, or a plain sheet that says why there is no picture. */
export function PageCanvas({ file, maxPx, width, height, first, crop, className, page = 0 }: Props) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const [ratio, setRatio] = useState(0.72);
  const [missing, setMissing] = useState<string | null>(null);
  const [drawn, setDrawn] = useState(false);
  const blank = file.ocrState === 'unsupported';

  useLayoutEffect(() => {
    let live = true;
    const show = ({ bitmap, code }: PageResult) => {
      const target = canvas.current;
      if (!bitmap || !target) {
        setMissing(code);
        return;
      }
      target.width = bitmap.width;
      target.height = bitmap.height;
      target.getContext('2d')?.drawImage(bitmap, 0, 0);
      setRatio(bitmap.width / bitmap.height);
      setDrawn(true);
    };
    setMissing(null);
    if (blank) return;
    const key = page ? `${pageKey(file)}#${page}` : pageKey(file);
    const cached = peekPage(key, maxPx);
    // Until the right size arrives, any decoded size of the same page beats a blank sheet.
    const standIn = cached ?? peekAny(key);
    if (standIn) show(standIn);
    let observer: IntersectionObserver | undefined;
    if (!cached) {
      if (!standIn) setDrawn(false);
      const load = () =>
        void loadPage(key, file.id, maxPx, first, page).then((result) => {
          if (live && (result.bitmap || !standIn)) show(result);
        });
      // Thumbnails far down a long list are not rendered until they come near.
      if (first || typeof IntersectionObserver === 'undefined') load();
      else {
        observer = new IntersectionObserver(
          (entries) => {
            if (!entries.some((entry) => entry.isIntersecting)) return;
            observer?.disconnect();
            load();
          },
          { rootMargin: '200px' },
        );
        observer.observe(canvas.current!.parentElement!);
      }
    }
    return () => {
      live = false;
      observer?.disconnect();
    };
  }, [file.id, file.sha256, file.rotatedDeg, maxPx, first, blank, page]);

  const size = fit(Math.max(ratio, crop ?? 0), width, height);
  const caption = blank ? file.ext.toUpperCase() : missing ? CAPTION[missing] ?? 'No picture' : null;
  return (
    <span className={`page ${className ?? ''}`} data-drawn={drawn} style={{ width: size.width, height: size.height }} aria-hidden="true">
      <canvas ref={canvas} />
      {caption && (
        <span className="page-caption">
          {missing === 'needsPassword' && <Icon name="lock" />}
          {caption}
        </span>
      )}
    </span>
  );
}
