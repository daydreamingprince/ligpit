import { useLayoutEffect, useState, type RefObject } from 'react';

/** The element's inner size, kept current. Falls back to the given size where nothing is laid out. */
export function useSize(ref: RefObject<HTMLElement | null>, width: number, height: number) {
  const [size, setSize] = useState({ width, height });
  useLayoutEffect(() => {
    const element = ref.current;
    if (!element) return;
    const measure = () => {
      const next = { width: element.clientWidth || width, height: element.clientHeight || height };
      setSize((now) => (now.width === next.width && now.height === next.height ? now : next));
    };
    measure();
    if (typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    return () => observer.disconnect();
  }, [ref, width, height]);
  return size;
}
