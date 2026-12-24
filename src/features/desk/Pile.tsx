import { memo, useEffect, useLayoutEffect, useRef, useSyncExternalStore } from 'react';
import { SmallPaper } from '../intake/SmallPaper';
import { Icon } from '../shell/Icon';
import { isGone, PageCanvas, PDF_UNAVAILABLE } from './PageCanvas';
import { useMissing } from './useMissing';
import { onTextSize, textSize } from '../shell/textSize';
import type { Paper } from './paperModel';

interface Props {
  papers: Paper[];
  currentId: number | null;
  reading: { done: number; total: number } | null;
  height: number;
  onSelect: (id: number) => void;
  onSeeAll: (filter: 'all' | 'look') => void;
}

export function Meter({ done, total }: { done: number; total: number }) {
  const fill = useRef<HTMLElement>(null);
  useLayoutEffect(() => {
    if (fill.current) fill.current.style.width = `${total ? (done / total) * 100 : 0}%`;
  }, [done, total]);
  return (
    <div className="batch">
      <span>
        Reading <span className="mono">{done} of {total}</span>
      </span>
      <span className="meter" role="progressbar" aria-label="Reading your files" aria-valuenow={done} aria-valuemin={0} aria-valuemax={total}>
        <i ref={fill} />
      </span>
    </div>
  );
}

interface RowProps {
  paper: Paper;
  selected: boolean;
  unavailable: boolean;
  gone: boolean;
  big: boolean;
  thumb: number;
  onSelect: (id: number) => void;
  remember: (id: number, code: string | null) => void;
}

/** Drawn again only when its own paper changes: there may be hundreds. */
const Row = memo(function Row({ paper, selected, unavailable, gone, big, thumb, onSelect, remember }: RowProps) {
  const note = gone ? 'File not found' : unavailable ? PDF_UNAVAILABLE : paper.stateLine;
  return (
    <li
      className={paper.needsLook ? 'look-at' : undefined}
      role="option"
      tabIndex={selected ? 0 : -1}
      aria-selected={selected}
      aria-label={note ? `${paper.title}, ${note}` : paper.title}
      // Enter here does not open the row: it files the paper, so the row says so.
      aria-describedby={selected && paper.ready ? 'pile-enter' : undefined}
      title={paper.title}
      data-keep-focus
      onClick={() => onSelect(paper.id)}
    >
      <span className="thumb">
        <SmallPaper paper={paper}>
          <PageCanvas
            file={paper.file}
            maxPx={240}
            width={big ? 128 : 46}
            height={thumb}
            crop={big ? 1.6 : 0.82}
            onMissing={(code) => remember(paper.id, code)}
          />
        </SmallPaper>
      </span>
      <span className="cap">
        <b>{paper.title}</b>
        {note && <small>{note}</small>}
      </span>
    </li>
  );
});

export function Pile({ papers, currentId, reading, height, onSelect, onSeeAll }: Props) {
  const list = useRef<HTMLUListElement>(null);
  const count = papers.length;
  // The heading takes 32px, and the reading line another 36. Each entry adds up to 68px of words.
  const words = useSyncExternalStore(onTextSize, textSize) / 100;
  const head = (reading ? 68 : 32) * words;
  const thumb = Math.floor(Math.min(80, (height - head) / Math.max(count, 1) - 68 * words));
  const big = count <= 5 && thumb >= 44;
  const look = papers.filter((paper) => paper.needsLook).length;
  const { missing, remember } = useMissing();

  // Whether the keyboard is in the list. A filed row is removed without saying it lost focus.
  const held = useRef(false);
  useEffect(() => {
    const selected = list.current?.querySelector<HTMLElement>('[aria-selected="true"]');
    selected?.scrollIntoView?.({ block: 'nearest' });
    const lost = held.current && document.activeElement === document.body;
    if (lost || list.current?.contains(document.activeElement)) selected?.focus();
  }, [currentId, count]);

  if (count < 2 && !reading) return null;

  return (
    <aside className="pile" aria-label="Waiting papers">
      <div className="pile-head">
        <h2 id="pile-title">
          Waiting <span className="mono">{count}</span>
        </h2>
        {reading && <Meter done={reading.done} total={reading.total} />}
        {count > 5 && look > 0 && (
          <button type="button" className="link look" data-keep-focus onClick={() => onSeeAll('look')}>
            {look === 1 ? '1 needs a look' : `${look} need a look`}
          </button>
        )}
      </div>
      <ul ref={list} className={`pile-list ${big ? 'big' : 'rows'}`} role="listbox" aria-labelledby="pile-title"
        onFocus={() => (held.current = true)}
        onBlur={(event) => {
          if (event.relatedTarget && !list.current!.contains(event.relatedTarget)) held.current = false;
        }}
      >
        {papers.map((paper) => (
          <Row
            key={paper.id}
            paper={paper}
            selected={paper.id === currentId}
            unavailable={missing[paper.id] === 'pdfUnavailable'}
            gone={isGone(missing[paper.id] ?? null)}
            big={big}
            thumb={big ? thumb : 56}
            onSelect={onSelect}
            remember={remember}
          />
        ))}
      </ul>
      <span id="pile-enter" hidden>
        Press Enter to file this paper.
      </span>
      {count > 5 && (
        <button type="button" className="tb all" data-keep-focus onClick={() => onSeeAll('all')}>
          <Icon name="grid" />
          See all {count}
        </button>
      )}
    </aside>
  );
}
