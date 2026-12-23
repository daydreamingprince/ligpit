import { memo, useCallback, useEffect, useRef, useState, type KeyboardEvent } from 'react';
import { RemoveButton } from '../remove/RemoveButton';
import { SmallPaper } from '../intake/SmallPaper';
import { Icon } from '../shell/Icon';
import { PageCanvas, PDF_UNAVAILABLE } from './PageCanvas';
import { useMissing } from './useMissing';
import type { Paper } from './paperModel';
import { Meter } from './Pile';

interface Props {
  papers: Paper[];
  currentId: number | null;
  filter: 'all' | 'look';
  reading: { done: number; total: number } | null;
  onFilter: (filter: 'all' | 'look') => void;
  onBack: () => void;
  onOpen: (id: number) => void;
}

/** The paper last moved to, so a visit to a drawer does not lose the place. */
let lastPlace: number | null = null;

interface CardProps {
  paper: Paper;
  current: boolean;
  active: boolean;
  unavailable: boolean;
  onPlace: (id: number) => void;
  onOpen: (id: number) => void;
  remember: (id: number, code: string | null) => void;
}

/** Drawn again only when its own paper changes: there may be hundreds. */
const Card = memo(function Card({ paper, current, active, unavailable, onPlace, onOpen, remember }: CardProps) {
  const note = unavailable ? PDF_UNAVAILABLE : paper.stateLine || paper.shelf || '';
  return (
    <li
      className={paper.needsLook ? 'look-at' : undefined}
      role="option"
      data-paper={paper.id}
      aria-selected={current}
      tabIndex={active ? 0 : -1}
      aria-label={`${paper.title}, ${note}`}
      title={paper.title}
      onFocus={() => onPlace(paper.id)}
      onClick={() => onOpen(paper.id)}
    >
      <span className="thumb">
        <SmallPaper paper={paper}>
          <PageCanvas
            file={paper.file}
            maxPx={240}
            width={112}
            height={104}
            onMissing={(code) => remember(paper.id, code)}
          />
        </SmallPaper>
      </span>
      <b>{paper.title}</b>
      {unavailable ? (
        <small>{PDF_UNAVAILABLE}</small>
      ) : paper.stateLine ? (
        <small className="warn">{paper.stateLine}</small>
      ) : (
        <small>{paper.shelf}</small>
      )}
    </li>
  );
});

export function WaitingGrid({ papers, currentId, filter, reading, onFilter, onBack, onOpen }: Props) {
  const list = useRef<HTMLUListElement>(null);
  const look = papers.filter((paper) => paper.needsLook);
  const shown = filter === 'look' ? look : papers;
  const [focused, setFocused] = useState(lastPlace ?? currentId);
  const { missing, remember } = useMissing();
  const active = shown.some((p) => p.id === focused) ? focused : shown[0]?.id;

  const opener = useRef(onOpen);
  opener.current = onOpen;
  const open = useCallback((id: number) => {
    lastPlace = null;
    opener.current(id);
  }, []);
  const place = useCallback((id: number) => {
    lastPlace = id;
    setFocused(id);
  }, []);

  useEffect(() => {
    list.current?.querySelector<HTMLElement>('[tabindex="0"]')?.focus();
  }, [filter]);

  // A removed paper takes the keyboard with it: hand it to the paper now marked.
  useEffect(() => {
    if (document.activeElement?.matches('body, .win')) list.current?.querySelector<HTMLElement>('[tabindex="0"]')?.focus();
  }, [papers.length]);

  const keys = (event: KeyboardEvent<HTMLUListElement>) => {
    if (event.key === 'Enter' || event.key === ' ') {
      event.preventDefault();
      event.stopPropagation();
      if (!event.repeat && active !== undefined && active !== null) {
        lastPlace = null;
        onOpen(active);
      }
      return;
    }
    const items = [...list.current!.children] as HTMLElement[];
    const columns = Math.max(1, items.filter((item) => item.offsetTop === items[0]!.offsetTop).length);
    const edge = event.key === 'Home' ? 0 : event.key === 'End' ? shown.length - 1 : null;
    if (edge !== null && shown[edge]) {
      event.preventDefault();
      event.stopPropagation();
      setFocused(shown[edge].id);
      items[edge]!.focus();
      return;
    }
    const by = ({ ArrowDown: columns, j: columns, ArrowUp: -columns, k: -columns, ArrowRight: 1, ArrowLeft: -1 } as Record<string, number>)[event.key];
    if (!by) return;
    event.preventDefault();
    event.stopPropagation();
    const at = shown.findIndex((p) => p.id === active);
    const next = Math.max(0, Math.min(shown.length - 1, at + by));
    setFocused(shown[next]!.id);
    items[next]!.focus();
  };

  return (
    <div className="allview">
      <div className="viewhead">
        <button type="button" className="tb" onClick={onBack}>
          <Icon name="back" />
          Back to desk <kbd>Esc</kbd>
        </button>
        <h1>Waiting</h1>
        <div className="seg" role="group" aria-label="Which papers">
          <button type="button" aria-pressed={filter === 'all'} onClick={() => onFilter('all')}>
            All <span className="mono">{papers.length}</span>
          </button>
          <button type="button" aria-pressed={filter === 'look'} onClick={() => onFilter('look')}>
            Need a look <span className="mono">{look.length}</span>
          </button>
        </div>
        {reading && <Meter done={reading.done} total={reading.total} />}
        {shown.filter((p) => p.id === active).map((p) => <RemoveButton key={p.id} id={p.id} title={p.title} />)}
      </div>
      {/* Always there, so that the words are spoken when they arrive. */}
      <div role="status">{shown.length === 0 && <p className="none-here">Nothing needs a look.</p>}</div>
      <ul ref={list} className="grid" role="listbox" aria-label="Waiting papers" onKeyDown={keys}>
        {shown.map((paper) => (
          <Card
            key={paper.id}
            paper={paper}
            current={paper.id === currentId}
            active={paper.id === active}
            unavailable={missing[paper.id] === 'pdfUnavailable'}
            onPlace={place}
            onOpen={open}
            remember={remember}
          />
        ))}
      </ul>
    </div>
  );
}
