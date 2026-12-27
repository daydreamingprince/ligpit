// One page drawn on a canvas, as the desk does it: the window's security policy shows no
// picture elements. A page is asked for only once it is near the view.
import { useEffect, useRef } from 'react';
import type { PdfCore, PdfPage } from './core';

export function PageImage({ core, page, maxPx = 340 }: { core: PdfCore; page: PdfPage; maxPx?: number }) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const { paper, index, damaged } = page;

  useEffect(() => {
    const el = canvas.current!;
    let gone = false;
    const load = async () => {
      try {
        const bitmap = await createImageBitmap(new Blob([await core.pageImage({ paper, index, damaged }, maxPx)]));
        if (!gone) {
          el.width = bitmap.width;
          el.height = bitmap.height;
          el.getContext('2d')?.drawImage(bitmap, 0, 0);
        }
        bitmap.close();
      } catch {
        // A page that cannot be drawn stays blank; refusals are shown where the page is used.
      }
    };
    if (typeof IntersectionObserver === 'undefined') void load();
    const seen = typeof IntersectionObserver === 'undefined' ? null : new IntersectionObserver((entries) => {
      if (entries.some((e) => e.isIntersecting)) {
        seen?.disconnect();
        void load();
      }
    }, { root: el.closest('.pdf-table'), rootMargin: '400px' });
    seen?.observe(el);
    return () => {
      gone = true;
      seen?.disconnect();
    };
  }, [core, paper, index, damaged, maxPx]);

  return <canvas ref={canvas} className="pdf-image" width={240} height={340} aria-hidden="true" />;
}
