import { useLayoutEffect, useRef, useState } from 'react';
import type { FileView } from '../../lib/ipc';
import { Icon } from '../shell/Icon';
import { pageKey, peekAny, peekPage, watchPage, type PageResult } from './pageImages';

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
  /** Called with the failure code when no picture can be shown, or null when one is. */
  onMissing?: (code: string | null) => void;
}

export const PDF_UNAVAILABLE = 'This copy of Ligpit can’t open PDFs.';
const NO_PICTURE = 'No picture';

const CAPTION: Record<string, string> = {
  needsPassword: 'Locked PDF',
  heicUnavailable: 'HEIC photo',
  tooLarge: 'Too large to show',
  pdfUnavailable: `${PDF_UNAVAILABLE} Your file is unchanged. Install Ligpit again.`,
  fileMissing: 'File not found',
  notFound: 'File not found',
};

/** The file itself is not there, so an older picture of it would mislead. */
export const isGone = (code: string | null) => code === 'fileMissing' || code === 'notFound';

function fit(ratio: number, width: number, height: number) {
  return width / height > ratio ? { width: height * ratio, height } : { width, height: width / ratio };
}

/** One page of a document on a canvas, or a plain sheet that says why there is no picture. */
export function PageCanvas({ file, maxPx, width, height, first, crop, className, page = 0, onMissing }: Props) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const [ratio, setRatio] = useState(0.72);
  const [missing, setMissing] = useState<string | null>(null);
  const [drawn, setDrawn] = useState(false);
  const blank = file.ocrState === 'unsupported';
  const notify = useRef(onMissing);
  notify.current = onMissing;
  const reported = useRef<string | null>(null);
  const report = (code: string | null) => {
    if (reported.current === code) return;
    reported.current = code;
    notify.current?.(code);
  };

  useLayoutEffect(() => {
    let live = true;
    const show = ({ bitmap, code }: PageResult) => {
      const target = canvas.current;
      if (!bitmap || !target) {
        if (isGone(code)) setDrawn(false);
        setMissing(code);
        report(code);
        return;
      }
      target.width = bitmap.width;
      target.height = bitmap.height;
      target.getContext('2d')?.drawImage(bitmap, 0, 0);
      setRatio(bitmap.width / bitmap.height);
      setDrawn(true);
      report(null);
    };
    setMissing(null);
    report(null);
    if (blank) return;
    const key = page ? `${pageKey(file)}#${page}` : pageKey(file);
    const cached = peekPage(key, maxPx);
    // Until the right size arrives, any decoded size of the same page beats a blank sheet.
    const standIn = cached ?? peekAny(key);
    if (standIn) show(standIn);
    let observer: IntersectionObserver | undefined;
    let release: (() => void) | undefined;
    if (!cached) {
      if (!standIn) setDrawn(false);
      const load = () => {
        const ask = watchPage(key, file.id, maxPx, first, page);
        release = ask.release;
        void ask.promise.then((result) => {
          if (live && (result.bitmap || !standIn || isGone(result.code))) show(result);
        });
      };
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
      release?.();
    };
  }, [file.id, file.sha256, file.rotatedDeg, maxPx, first, blank, page]);

  const size = fit(Math.max(ratio, crop ?? 0), width, height);
  const caption = blank ? file.ext.toUpperCase() : missing ? CAPTION[missing] ?? NO_PICTURE : null;
  const tight = Math.min(width, height) <= 48;
  // No sentence fits a box this small, so it takes a mark and keeps the words as its name.
  const marked = tight && !!missing;
  return (
    <span
      className={`page ${className ?? ''}`}
      data-drawn={drawn}
      data-tight={tight ? 'true' : undefined}
      style={{ width: size.width, height: size.height }}
      role={caption ? 'img' : undefined}
      aria-label={caption ?? undefined}
      aria-hidden={caption ? undefined : 'true'}
    >
      <canvas ref={canvas} />
      {caption && (
        <span className={`page-caption${marked ? ' mark' : ''}`}>
          {marked ? (
            <Icon name={missing === 'needsPassword' ? 'lock' : 'page'} />
          ) : (
            <>
              {missing === 'needsPassword' && <Icon name="lock" />}
              {caption}
            </>
          )}
        </span>
      )}
    </span>
  );
}
