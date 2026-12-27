// A long PDF draws only the rows in view. Each file's list keeps its full height with padding,
// so the scroll bar, the torn edges and the place of every page stay where they would be.
import { useCallback, useEffect, useLayoutEffect, useState, type CSSProperties, type RefObject } from 'react';
import type { Sheet } from './layout';

/** Above this many pages the desk is windowed. */
export const WINDOW_AFTER = 100;
const EXTRA_ROWS = 2;
/** Drawn before the desk has been measured. */
const FIRST_DRAW = 60;

interface Measures {
  cols: number;
  row: number;
  gap: number;
  height: number;
  top: number;
  /** Where each file's list starts, from the top of the scrolled desk. */
  lists: number[];
}

export function useWindowed(desk: RefObject<HTMLDivElement | null>, runs: Sheet[][], starts: number[]) {
  const windowed = runs.reduce((n, run) => n + run.length, 0) > WINDOW_AFTER;
  const [m, setM] = useState<Measures | null>(null);

  const measure = useCallback(() => {
    const view = desk.current;
    if (!view) return;
    const lists = [...view.querySelectorAll<HTMLElement>('ol[data-run]')];
    const style = lists[0] && getComputedStyle(lists[0]);
    const tile = view.querySelector<HTMLElement>('li');
    setM((was) => {
      const next: Measures = {
        cols: style?.gridTemplateColumns.split(' ').length || was?.cols || 1,
        row: tile?.offsetHeight || was?.row || 160,
        gap: parseFloat(style?.rowGap ?? '') || 0,
        height: view.clientHeight,
        top: view.scrollTop,
        lists: lists.map((list) => Math.round(list.getBoundingClientRect().top - view.getBoundingClientRect().top + view.scrollTop)),
      };
      return was && JSON.stringify(was) === JSON.stringify(next) ? was : next;
    });
  }, [desk]);

  useLayoutEffect(() => {
    if (windowed) measure();
  });
  useEffect(() => {
    if (!windowed || typeof ResizeObserver === 'undefined') return;
    const watch = new ResizeObserver(measure);
    watch.observe(desk.current!);
    return () => watch.disconnect();
  }, [windowed, desk, measure]);

  /** The pages of one file that are drawn: from and up to, not counting the second. */
  const range = (run: number): [number, number] => {
    const length = runs[run]!.length;
    if (!windowed) return [0, length];
    if (!m) return [0, Math.min(length, FIRST_DRAW)];
    const step = m.row + m.gap;
    const rows = Math.ceil(length / m.cols);
    const above = m.top - (m.lists[run] ?? 0);
    const first = Math.max(0, Math.min(rows, Math.floor(above / step) - EXTRA_ROWS));
    const end = Math.max(first, Math.min(rows, Math.ceil((above + m.height) / step) + EXTRA_ROWS));
    return [Math.min(length, first * m.cols), Math.min(length, end * m.cols)];
  };
  const ranges = runs.map((_, i) => range(i));
  const shownAt = ranges.findIndex(([a, b]) => b > a);

  return {
    windowed,
    cols: m?.cols ?? 1,
    onScroll: windowed ? measure : undefined,
    first: (run: number) => ranges[run]![0],
    slice: (run: number) => runs[run]!.slice(...ranges[run]!),
    shows: (at: number) => ranges.some(([a, b], i) => at >= starts[i]! + a && at < starts[i]! + b),
    firstShown: shownAt < 0 ? 0 : starts[shownAt]! + ranges[shownAt]![0],
    pad: (run: number): CSSProperties | undefined => {
      if (!windowed || !m) return undefined;
      const step = m.row + m.gap;
      const rows = Math.ceil(runs[run]!.length / m.cols);
      const [a, b] = ranges[run]!;
      if (a === b) return { paddingTop: rows * step - m.gap };
      return { paddingTop: (a / m.cols) * step, paddingBottom: (rows - Math.ceil(b / m.cols)) * step };
    },
    /** Scrolls so that the page at this place is in view, and so drawn. */
    reveal: (at: number) => {
      const view = desk.current;
      if (!windowed || !m || !view) return;
      const run = starts.filter((start) => start <= at).length - 1;
      const top = (m.lists[run] ?? 0) + Math.floor((at - starts[run]!) / m.cols) * (m.row + m.gap);
      if (top < view.scrollTop + m.gap) view.scrollTop = top - 40;
      else if (top + m.row > view.scrollTop + view.clientHeight - 40) view.scrollTop = top + m.row - view.clientHeight + 40;
      measure();
    },
  };
}
