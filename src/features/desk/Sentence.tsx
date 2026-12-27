import { useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent, type ReactNode } from 'react';
import { SHELVES, type Shelf } from '../../lib/ipc';
import { Icon } from '../shell/Icon';
import { formatDate, parseDate } from './format';
import { NOTES, readerNote, SLOT_LABEL, split, type MessageKey, type Slot } from './messages';
import { AmountControls, MoneyButton } from '../money/MoneyMenu';
import { parseTyped } from '../money/money';
import { placeholderFor, plainSentence, slotValue, type Edits, type Paper } from './paperModel';

interface Props {
  paper: Paper;
  edits: Edits;
  menuOpen: boolean;
  /** Enter was pressed with no drawer chosen. */
  nudge: boolean;
  slowRead: boolean;
  /** No other paper is ready to file, so the reading sentence must not point to one. */
  alone?: boolean;
  onEdit: (patch: Edits) => void;
  onRestore: (previous: Edits) => void;
  onShelf: (shelf: Shelf) => void;
  onMenu: (open: boolean) => void;
  onByHand: () => void;
  onFile: () => void;
  onPdfPages?: () => void;
  /** Gives the keyboard back to the desk after a word is finished. */
  onDone: () => void;
}

export type Field = 'item' | 'store' | 'date' | 'name' | 'remind' | 'amount';

interface EditableProps {
  field: Field;
  value: string;
  placeholder: string;
  doubtful: boolean;
  onInput: (text: string) => void;
  onCommit: (text: string) => void;
  onCancel: () => void;
  onDone: () => void;
}

export function Editable({ field, value, placeholder, doubtful, onInput, onCommit, onCancel, onDone }: EditableProps) {
  const element = useRef<HTMLSpanElement>(null);
  const cancelled = useRef(false);

  // The browser owns the text while it is being typed; write it only when it is not.
  useLayoutEffect(() => {
    const el = element.current;
    if (!el || document.activeElement === el) return;
    // A browser can leave a <br> behind in an emptied word, which would hide the placeholder.
    if (el.textContent !== value || (!value && el.firstChild)) el.textContent = value;
  });

  const keys = (event: KeyboardEvent<HTMLSpanElement>) => {
    if (event.key !== 'Enter' && event.key !== 'Escape') return;
    event.preventDefault();
    event.stopPropagation();
    cancelled.current = event.key === 'Escape';
    element.current?.blur();
    onDone();
  };

  return (
    <span
      ref={element}
      className={`ed${doubtful ? ' doubt' : ''}${field === 'date' || field === 'remind' || field === 'amount' ? ' nw' : ''}${field === 'amount' ? ' sum' : ''}`}
      contentEditable="plaintext-only"
      suppressContentEditableWarning
      role="textbox"
      tabIndex={0}
      spellCheck={false}
      aria-label={`${SLOT_LABEL[field]}${value ? '' : `, ${placeholder}`}${doubtful ? ', please check' : ''}`}
      data-placeholder={placeholder}
      onInput={(event) => onInput((event.currentTarget.textContent ?? '').replace(/\n/g, ' '))}
      onFocus={() => {
        cancelled.current = false;
      }}
      onBlur={(event) => {
        const el = event.currentTarget;
        if (!el.textContent?.trim()) el.textContent = '';
        if (cancelled.current) onCancel();
        else onCommit((el.textContent ?? '').trim());
        window.getSelection()?.removeAllRanges();
      }}
      onKeyDown={keys}
    />
  );
}

export function DrawerMenu({ chosen, onShelf, onClose }: { chosen: Shelf | null; onShelf: (shelf: Shelf) => void; onClose: () => void }) {
  const menu = useRef<HTMLDivElement>(null);

  useLayoutEffect(() => {
    const el = menu.current;
    if (!el) return;
    // With no drawer chosen the menu itself takes focus, so a second Enter picks nothing.
    const checked = el.querySelector<HTMLElement>('[aria-checked="true"]');
    (checked ?? el).focus();
    const anchor = el.parentElement!.querySelector<HTMLElement>('.chip')!.getBoundingClientRect();
    const win = el.closest('.win')?.getBoundingClientRect();
    const column = el.parentElement!.getBoundingClientRect();
    if (!win) return;
    // Below the drawer's name if it fits in the window, otherwise above it.
    let top = anchor.bottom + 6;
    if (top + el.offsetHeight > win.bottom - 8) top = anchor.top - el.offsetHeight - 6;
    el.style.top = `${Math.max(win.top + 56, top) - column.top}px`;
    el.style.left = `${Math.min(anchor.left, win.right - el.offsetWidth - 8) - column.left}px`;
  }, []);

  useEffect(() => {
    const outside = (event: Event) => {
      const target = event.target as Element;
      if (!menu.current?.contains(target) && !target.closest?.('.chip')) onClose();
    };
    document.addEventListener('mousedown', outside);
    return () => document.removeEventListener('mousedown', outside);
  }, [onClose]);

  const keys = (event: KeyboardEvent<HTMLDivElement>) => {
    const items = [...menu.current!.querySelectorAll<HTMLElement>('button')];
    const at = items.indexOf(event.target as HTMLElement);
    if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      onClose();
      document.querySelector<HTMLElement>('.chip')?.focus();
    } else if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault();
      event.stopPropagation();
      const by = event.key === 'ArrowDown' ? 1 : -1;
      const next = at < 0 ? (by > 0 ? 0 : items.length - 1) : (at + by + items.length) % items.length;
      items[next]!.focus();
    } else if (event.key === 'Tab') onClose();
    else if (/^[1-6]$/.test(event.key)) {
      event.preventDefault();
      event.stopPropagation();
      onShelf(SHELVES[Number(event.key) - 1]!);
    } else if (event.key === 'Enter' || event.key === ' ') event.stopPropagation();
  };

  return (
    <div ref={menu} className="pop" role="menu" aria-label="Choose a drawer" tabIndex={-1} onKeyDown={keys}>
      {SHELVES.map((shelf, i) => (
        <button
          key={shelf}
          type="button"
          role="menuitemradio"
          aria-checked={chosen === shelf}
          className={`p-${shelf.toLowerCase()}`}
          onClick={() => onShelf(shelf)}
        >
          <kbd>{i + 1}</kbd>
          <i />
          {shelf}
        </button>
      ))}
    </div>
  );
}

function sizeFor(length: number) {
  return length > 185 ? 'dense' : length > 130 ? 'compact' : '';
}

export function Sentence(props: Props) {
  const { paper, edits, menuOpen, nudge, slowRead, alone, onEdit, onRestore, onShelf, onMenu, onByHand, onFile, onPdfPages, onDone } = props;
  const before = useRef<Edits>({});
  // While the name is being typed its sentence stays, whatever reading finds meanwhile.
  const [naming, setNaming] = useState<{ id: number; keys: MessageKey[] } | null>(null);
  const scroll = useRef<HTMLDivElement>(null);
  const reading = paper.state === 'reading';
  const pdf = paper.file.ext.toLowerCase() === 'pdf';
  const unread = paper.unread.date !== null || paper.unread.remind !== null;
  const canFile = paper.ready && !!paper.shelf && !unread;

  // Some buttons here go away when they are used. If the keyboard was on one, it is taken on
  // to whatever comes next: the date while a word needs a look, the drawer while there is none,
  // otherwise File it. A mouse press never gives these buttons the keyboard.
  const section = useRef<HTMLElement>(null);
  const follow = useRef<number | null>(null);
  const followFrom = (button: HTMLElement) => {
    if (document.activeElement === button) follow.current = paper.id;
  };
  useLayoutEffect(() => {
    if (follow.current === null) return;
    const at = document.activeElement;
    const lost = !at || at === document.body || at.matches('.win') || !!section.current?.contains(at);
    if (follow.current !== paper.id || !lost) {
      follow.current = null;
    } else if (!paper.ready) {
      // Still being described: wait on the desk, where the keys work.
      onDone();
    } else {
      follow.current = null;
      const words = unread || paper.doubts.has('date') || paper.doubts.has('store') || paper.doubts.has('item');
      const next = words
        ? section.current?.querySelector<HTMLElement>(`[role="textbox"][aria-label^="${SLOT_LABEL.date}"]`)
        : section.current?.querySelector<HTMLElement>(paper.shelf ? '.acts button' : '.chip');
      if (next) next.focus();
      else onDone();
    }
  });

  // The last paper takes the whole sentence with it: give the keyboard back to the desk first.
  const leaving = useRef(onDone);
  leaving.current = onDone;
  useLayoutEffect(() => {
    const here = section.current;
    return () => {
      if (here?.contains(document.activeElement)) leaving.current();
    };
  }, []);

  // Long sentences step down; so does one that would otherwise scroll.
  useLayoutEffect(() => {
    const box = scroll.current;
    const sentence = box?.querySelector<HTMLElement>('.sentence');
    if (!box || !sentence) return;
    const base = sizeFor(plainSentence(paper).length);
    sentence.dataset.len = base;
    if (box.scrollHeight > box.clientHeight + 1) sentence.dataset.len = base === 'compact' ? 'dense' : 'compact';
    markMore();
  });

  // Text that goes on below fades out, so it is clear there is more to scroll to.
  const markMore = () => {
    const box = scroll.current;
    box?.toggleAttribute('data-more', box.scrollHeight - box.scrollTop - box.clientHeight > 1);
  };
  useEffect(() => {
    const box = scroll.current;
    if (!box || typeof ResizeObserver === 'undefined') return;
    const sizes = new ResizeObserver(markMore);
    sizes.observe(box);
    for (const child of box.children) sizes.observe(child);
    return () => sizes.disconnect();
  }, [paper.id, paper.state]);

  const field = (slot: Field): ReactNode => {
    const dateLike = slot === 'date' || slot === 'remind';
    const bad = slot === 'date' ? 'badDate' : 'badRemind';
    const apply = (text: string) => {
      if (slot === 'amount') return; // read when the word is finished, not while it is half typed
      if (!dateLike) return onEdit({ [slot]: text });
      const iso = parseDate(text);
      if (iso) onEdit(slot === 'date' ? { date: iso, altDate: undefined, badDate: undefined } : { remind: iso, badRemind: undefined });
    };
    const unreadHere = dateLike && paper.unread[slot] !== null;
    return (
      <span
        key={`${paper.id}-${slot}`}
        onFocus={() => {
          before.current = edits;
          if (slot === 'name') setNaming({ id: paper.id, keys: paper.keys });
        }}
        onBlur={() => setNaming(null)}
      >
        <Editable
          field={slot}
          value={slotValue(paper, slot)}
          placeholder={placeholderFor(paper, slot)}
          doubtful={unreadHere || (slot === 'amount' ? !!paper.money?.doubtful : slot !== 'name' && slot !== 'remind' && paper.doubts.has(slot))}
          onInput={apply}
          onCommit={(text) => {
            if (slot === 'amount') {
              const was = before.current;
              if (text === slotValue(paper, 'amount')) return;
              const typed = text ? parseTyped(text, paper.money?.currency ?? null) : null;
              if (!text) onEdit({ amount: '', badAmount: undefined });
              else if (typed) onEdit({ amount: typed.decimal, currency: typed.currency ?? was.currency, badAmount: undefined });
              else onRestore({ ...was, badAmount: text });
              return;
            }
            if (!dateLike) return;
            if (!text) {
              // An emptied date falls back to the suggestion; an emptied reminder is removed.
              if (slot === 'remind') onEdit({ remind: '', badRemind: undefined });
              else onRestore({ ...before.current, date: undefined, badDate: undefined });
            } else if (!parseDate(text)) {
              // Half-typed readings are dropped: the last committed date stays underneath the typed text.
              onRestore({ ...before.current, [bad]: text });
            }
          }}
          onCancel={() => onRestore(dateLike ? { ...before.current, [bad]: undefined } : before.current)}
          onDone={onDone}
        />
      </span>
    );
  };

  const slot = (name: Slot): ReactNode => {
    if (name === 'shelf') {
      return (
        <button
          type="button"
          className={`chip ${paper.shelf ? `p-${paper.shelf.toLowerCase()} on` : 'none'}${paper.doubts.has('shelf') ? ' doubt' : ''}`}
          data-keep-focus
          aria-haspopup="menu"
          aria-expanded={menuOpen}
          aria-label={paper.shelf ? `Drawer: ${paper.shelf}. Change` : `${placeholderFor(paper, 'shelf')} Drawer not chosen`}
          onClick={() => onMenu(!menuOpen)}
        >
          {paper.shelf ?? placeholderFor(paper, 'shelf')}
        </button>
      );
    }
    if (name === 'altDate') {
      return (
        <button
          type="button"
          className="ed alt"
          data-keep-focus
          aria-label={`Use ${formatDate(paper.altDate!)} instead`}
          onClick={(event) => {
            followFrom(event.currentTarget);
            onEdit({ date: paper.altDate!, altDate: paper.date, badDate: undefined });
          }}
        >
          {formatDate(paper.altDate!)}
        </button>
      );
    }
    if (name === 'amount') {
      return (
        <>
          {field('amount')}
          {paper.money && !paper.money.currency && <>{' '}<MoneyButton money={paper.money} inline onEdit={onEdit} /></>}
        </>
      );
    }
    return field(name);
  };

  const keys = naming?.id === paper.id ? naming.keys : paper.keys;
  const words = keys.map((key) => {
    const parts = split(alone && key === 'reading' ? 'reading.only' : key);
    const out: ReactNode[] = [];
    for (let i = 0; i < parts.length; i += 1) {
      const part = parts[i]!;
      if (part.text !== undefined) out.push(part.text);
      else if (part.slot === 'shelf' && /^[.。]/.test(parts[i + 1]?.text ?? '')) {
        // The period stays on the chip's line.
        const rest = parts[i + 1]!.text!;
        out.push(
          <span className="nw" key="shelf">
            {slot('shelf')}
            {rest[0]}
          </span>,
          rest.slice(1),
        );
        i += 1;
      } else out.push(<span key={part.slot} className="slot">{slot(part.slot!)}</span>);
    }
    return (
      <span key={key}>
        {out}{' '}
      </span>
    );
  });

  const note =
    unread ? NOTES.badDate
    : edits.badAmount !== undefined ? NOTES.badAmount
    : paper.state === 'locked' ? NOTES.locked
    : paper.state === 'unreadable' ? (pdf ? NOTES.unreadablePdf : NOTES.unreadable)
    : paper.state === 'waiting' ? readerNote(paper.file.ocrDetail)
    : paper.doubts.has('date') ? (paper.altDate ? NOTES.dateDoubt : NOTES.dateGuess)
    : paper.doubts.has('store') || paper.doubts.has('item') ? NOTES.wordDoubt
    : paper.doubts.has('shelf') ? NOTES.shelfDoubt
    : paper.money && paper.money.direction !== 'notPayment' && !paper.money.currency ? NOTES.currencyUnknown
    : paper.money?.doubtful ? NOTES.amountDoubt
    : null;

  return (
    <section ref={section} className={`say${nudge ? ' nudge' : ''}${unread ? ' unread' : ''}`} aria-label="About this paper">
      <div className="say-mid">
        <div className="say-scroll" ref={scroll} onScroll={markMore}>
          <p className="sentence">{words}</p>
          <div role="status">
            {reading && slowRead && <p className="note"><Icon name="info" /><span>{NOTES.slowFirstRead}</span></p>}
          </div>
          {!reading && note && (
            <p className="note" role={unread || edits.badAmount !== undefined ? 'alert' : undefined}>
              <Icon name={paper.state === 'locked' && !unread ? 'lock' : 'info'} />
              <span>{note}</span>
            </p>
          )}
          {!reading && paper.ready && paper.money && <AmountControls money={paper.money} onEdit={onEdit} />}
          {!reading && paper.ready && (
            <p className="saved">
              Will be saved as <span data-filename>{paper.filename}</span>
            </p>
          )}
        </div>
        <div className="acts">
          {!reading && !paper.ready ? null : reading ? (
            <button type="button" className="secondary" data-keep-focus onClick={(event) => {
              followFrom(event.currentTarget);
              onByHand();
            }}>
              Fill it in by hand
            </button>
          ) : (
            <>
              <button
                type="button"
                className="primary large"
                data-keep-focus
                aria-disabled={!canFile}
                aria-describedby={canFile ? undefined : 'file-hint'}
                onClick={(event) => {
                  if (event.detail < 2) onFile();
                }}
              >
                File it <kbd>⏎</kbd>
              </button>
              {onPdfPages && (
                <button type="button" className="secondary" data-keep-focus onClick={onPdfPages}>
                  PDF pages
                </button>
              )}
            </>
          )}
        </div>
        <p className="hint" id="file-hint">
          {!paper.ready ? ''
          : unread ? <>Change the date, or press <kbd>Esc</kbd> to put the old one back.</>
          : nudge && !paper.shelf ? <>Choose a drawer first: press <kbd>1</kbd> to <kbd>6</kbd>.</>
          : !paper.shelf ? <>Press <kbd>1</kbd> to <kbd>6</kbd> to choose a drawer.</>
          : onPdfPages && pdf ? 'Split it, join it, turn or remove pages.'
          : 'Underlined words can be changed.'}
        </p>
      </div>
      {menuOpen && !reading && <DrawerMenu chosen={paper.shelf} onShelf={onShelf} onClose={() => onMenu(false)} />}
    </section>
  );
}
