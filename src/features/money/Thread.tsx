// The dashed thread from the chosen line to the paper it brought out.
import { useLayoutEffect, useRef, useState } from 'react';

export function Thread({ of }: { of: string }) {
  const svg = useRef<SVGSVGElement>(null);
  const [ends, setEnds] = useState<[number, number, number, number] | null>(null);
  useLayoutEffect(() => {
    const desk = svg.current!.parentElement!;
    const measure = () => {
      const line = desk.querySelector('.rc-line[aria-pressed="true"]')?.getBoundingClientRect();
      const paper = desk.querySelector('.behind-paper')?.getBoundingClientRect();
      const base = desk.getBoundingClientRect();
      // Only with the paper to the right of the receipt, and never across other words.
      if (!line || !paper || paper.left - line.right < 24) return setEnds(null);
      const y = line.top + line.height / 2;
      const to = Math.max(paper.top + 24, Math.min(paper.bottom - 24, y));
      setEnds([line.right - base.left + 2, y - base.top, paper.left - base.left - 2, to - base.top]);
    };
    measure();
    const scroller = desk.parentElement!;
    scroller.addEventListener('scroll', measure, { passive: true });
    window.addEventListener('resize', measure);
    // The paper grows when its picture arrives, and settles after sliding in.
    const watch = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(measure);
    const column = desk.querySelector('.money-paper');
    if (column) watch?.observe(column);
    column?.addEventListener('animationend', measure);
    return () => {
      scroller.removeEventListener('scroll', measure);
      window.removeEventListener('resize', measure);
      column?.removeEventListener('animationend', measure);
      watch?.disconnect();
    };
  }, [of]);
  const [x1, y1, x2, y2] = ends ?? [0, 0, 0, 0];
  const bend = (x2 - x1) / 2;
  return (
    <svg ref={svg} className="money-thread" aria-hidden="true">
      {ends && (
        <>
          <path d={`M${x1} ${y1}C${x1 + bend} ${y1} ${x2 - bend} ${y2} ${x2} ${y2}`} />
          <circle cx={x1} cy={y1} r="3" />
          <circle cx={x2} cy={y2} r="3" />
        </>
      )}
    </svg>
  );
}
