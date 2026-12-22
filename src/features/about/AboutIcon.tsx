import { useEffect, useRef } from 'react';
import { ICON_WEBP } from './iconData';

export function AboutIcon() {
  const canvas = useRef<HTMLCanvasElement>(null);
  useEffect(() => {
    if (typeof createImageBitmap !== 'function') return; // the test DOM has no image decoder
    const bytes = Uint8Array.from(atob(ICON_WEBP), (c) => c.charCodeAt(0));
    void createImageBitmap(new Blob([bytes], { type: 'image/webp' })).then((bitmap) => {
      canvas.current?.getContext('2d')?.drawImage(bitmap, 0, 0);
    });
  }, []);
  return <canvas ref={canvas} width={512} height={512} aria-hidden="true" />;
}
