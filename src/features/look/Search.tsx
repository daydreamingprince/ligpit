import { useEffect, useRef, useState, type KeyboardEvent, type ReactNode } from 'react';
import { errorCode, getFile, search, type FileView, type SearchResult, type Shelf } from '../../lib/ipc';
import { isGone, PageCanvas, PDF_UNAVAILABLE } from '../desk/PageCanvas';
import { useMissing } from '../desk/useMissing';
import { formatDate, safeName, titleFromFilename } from '../desk/format';
import { dateIn, snippetParts, titleParts } from './snippet';
import { useLayer } from './useLayer';
import { rememberName } from './names';
import './search.css';

const WAIT_MS = 120;
/** The most one search returns. */
const MOST = 30;
const GONE = 'This file is no longer in its folder.';

/** A paper filed since the app was opened. */
export interface Recent {
  id: number;
  title: string;
  shelf: Shelf | null;
  date?: string | null;
}

interface Props {
  /** Newest first. Shown before anything is typed. */
  recent: Recent[];
  /** What the desk calls each waiting paper, so search calls it the same. */
  titles?: ReadonlyMap<number, string>;
  /** The words searched for last time, kept and selected. */
  last: string;
  onQuery: (query: string) => void;
  indexing: boolean;
  onOpen: (id: number) => void;
  onClose: () => void;
  /** Changes when a paper is turned, moved or renamed, so its picture is read again. */
  revision?: number;
}

/** The small picture of a result's first page. A picture the desk already decoded is reused. */
function Thumb({ id, revision, onMissing }: { id: number; revision?: number; onMissing: (id: number, code: string | null) => void }) {
  const [file, setFile] = useState<FileView | null>(null);
  useEffect(() => {
    let live = true;
    getFile(id)
      .then((found) => live && setFile(found))
      .catch((error) => live && isGone(errorCode(error)) && onMissing(id, errorCode(error)));
    return () => {
      live = false;
    };
  }, [id, revision]);
  return (
    <span className="hit-thumb">
      {file && <PageCanvas file={file} maxPx={240} width={34} height={42} onMissing={(code) => onMissing(id, code)} />}
    </span>
  );
}

export function Search({ recent, titles, last, onQuery, indexing, onOpen, onClose, revision }: Props) {
  const [query, setQuery] = useState(last);
  // The answer is kept with its question, so an old one is never shown under new words.
  const [answer, setAnswer] = useState<{ query: string; results: SearchResult[] | null; dated: SearchResult[]; capped: boolean } | null>(null);
  const [active, setActive] = useState(0);
  const { missing, remember } = useMissing();
  const field = useRef<HTMLInputElement>(null);
  const asked = query.trim();

  useEffect(() => {
    if (!asked) return;
    let live = true;
    const timer = setTimeout(() => {
      const date = dateIn(asked);
      const plainly = search(asked).catch(() => null);
      // A date is also looked for the way file names write it, so "March 2024" finds 2024-03.
      const byDate = !date ? null : date.iso === asked ? plainly : search(date.iso).catch(() => null);
      Promise.all([plainly, byDate]).then(([results, found]) => {
        if (!live) return;
        const dated = (found ?? []).filter((r) => r.date?.startsWith(date!.iso)).sort((a, b) => b.date!.localeCompare(a.date!));
        [...(results ?? []), ...dated].forEach((r) => rememberName(r.id, r.filename));
        const capped = [results, found].some((list) => (list?.length ?? 0) >= MOST);
        setAnswer({ query: asked, results, dated, capped });
        setActive(0);
      });
    }, WAIT_MS);
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [asked]);

  // The last answer stays on screen until the next one arrives, so the list does not blink while typing.
  const shown = asked ? answer : null;
  const busy = !!asked && answer?.query !== asked;
  const sought = shown?.query ?? '';
  const date = dateIn(sought);
  const dated = shown?.results ? shown.dated : [];
  const others = shown?.results?.filter((r) => !dated.some((d) => d.id === r.id)) ?? [];
  const names = others.filter((r) => r.nameMatch);
  const words = others.filter((r) => !r.nameMatch);
  const rows = shown ? [...dated, ...names, ...words] : recent;

  useEffect(() => {
    document.getElementById(`hit-${rows[active]?.id}`)?.scrollIntoView?.({ block: 'nearest' });
  }, [active, rows]);

  const keys = (event: KeyboardEvent) => {
    if (event.key === 'Escape') onClose();
    else if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault();
      setActive(Math.max(0, Math.min(rows.length - 1, active + (event.key === 'ArrowDown' ? 1 : -1))));
    } else if (event.key === 'Enter' && !event.repeat && !busy && rows[active]) {
      event.preventDefault();
      onOpen(rows[active]!.id);
    }
  };
  const layer = useLayer(keys);
  useEffect(() => {
    field.current?.focus();
    field.current?.select();
  }, []);

  const marks = (parts: { text: string; marked: boolean }[]) =>
    parts.map((part, i) => (part.marked ? <mark key={i}>{part.text}</mark> : part.text));

  const row = (
    r: { id: number; shelf: Shelf | null },
    at: number,
    title: string,
    when?: ReactNode,
    why?: { label: string; parts: { text: string; marked: boolean }[] } | null,
  ) => {
    const code = missing[r.id] ?? null;
    const note = isGone(code) ? GONE : code === 'pdfUnavailable' ? PDF_UNAVAILABLE : null;
    return (
      <div
        key={r.id}
        id={`hit-${r.id}`}
        role="option"
        aria-selected={at === active}
        className={`hit p-${(r.shelf ?? 'none').toLowerCase()}`}
        onMouseDown={(event) => event.preventDefault()}
        onClick={() => onOpen(r.id)}
      >
        <i aria-hidden="true" />
        <Thumb id={r.id} revision={revision} onMissing={remember} />
        <span className="hit-title">{marks(titleParts(title, sought))}</span>
        <span className="hit-place">
          <span className="hit-drawer">{r.shelf ?? 'On your desk'}</span>{' '}
          {when && <span className="hit-date mono">{when}</span>}
        </span>
        {why && (
          <span className="hit-words">
            <span className="hit-why">{why.label}</span> {marks(why.parts)}
          </span>
        )}
        {note && <span className="hit-note">{note}</span>}
      </div>
    );
  };

  const found = (r: SearchResult, at: number, byDate: boolean) => {
    // A match on the file's name keeps the name, so the matched part can be seen.
    const title = (!r.nameMatch && titles?.get(r.id)) || titleFromFilename(r.filename);
    const day = r.date ? formatDate(r.date) : r.year;
    const why =
      r.matchedIn !== 'name' && r.snippet
        ? { label: 'On the page:', parts: snippetParts(r.snippet) }
        : // A name can match on a part the title leaves out, so the whole file name is shown.
          !byDate && !titleParts(title, sought).some((part) => part.marked)
          ? // With one or two letters the core matches mid-word and marks the file name itself.
            { label: 'File name:', parts: sought.length <= 2 ? snippetParts(r.snippet) : titleParts(safeName(r.filename), sought) }
          : null;
    return row(r, at, title, byDate ? <mark>{day}</mark> : day, why);
  };

  const group = (label: string, list: SearchResult[], from: number, byDate = false) =>
    list.length > 0 && (
      <div role="group" aria-label={label}>
        <h2 aria-hidden="true">{label} · {list.length}</h2>
        {list.map((r, i) => found(r, from + i, byDate))}
      </div>
    );

  const count = rows.length === 1 ? '1 file' : `${rows.length} files`;
  const nothing = !!shown?.results && !rows.length;

  return (
    <div className="scrim" onMouseDown={(event) => event.target === event.currentTarget && onClose()}>
      <div className="search" role="dialog" aria-modal="true" aria-label="Search" {...layer}>
        <input
          ref={field}
          type="search"
          role="combobox"
          aria-label="Search names and words"
          aria-expanded={rows.length > 0}
          aria-controls="hits"
          aria-activedescendant={rows[active] ? `hit-${rows[active]!.id}` : undefined}
          placeholder="Search names and words"
          autoComplete="off"
          spellCheck={false}
          value={query}
          onChange={(event) => {
            setQuery(event.target.value);
            onQuery(event.target.value);
            setActive(0);
          }}
        />
        {indexing && <p className="search-note">Still indexing your files. Results may be incomplete.</p>}
        <div id="hits" role="listbox" aria-label="Results" aria-busy={busy} className="hits">
          {!shown && recent.length > 0 && (
            <div role="group" aria-label="Recent">
              <h2 aria-hidden="true">Recent</h2>
              {recent.map((r, i) => row(r, i, r.title, r.date && formatDate(r.date)))}
            </div>
          )}
          {date && group(`Dated ${date.label}`, dated, 0, true)}
          {group('Names', names, dated.length)}
          {group('Words inside', words, dated.length + names.length)}
        </div>
        <p className={`search-state${!rows.length ? ' alone' : ''}`} role="status">
          {!asked ? 'Type a name, a store or any word on the page.'
          : !shown ? ''
          : !shown.results ? 'Search isn’t ready. Your files are unchanged. Try again in a moment.'
          : !rows.length ? `No files match “${sought}”. Try fewer words, or part of a name.`
          : shown.capped ? `${count}. There may be more, so add a word.`
          : `${count}. Arrows to move, Enter to look.`}
        </p>
        {!asked && <p className="search-also">A date works too, such as March 2024.</p>}
        {nothing && (
          <ul className="search-tips" role="list" aria-label="What to try">
            {sought.length <= 2 ? (
              <li>With one or two letters, only file names are searched. Type more.</li>
            ) : (
              <>
                <li>Check the spelling, or type just the start of a word.</li>
                <li>Try the shop, the item, or a month such as March 2024.</li>
              </>
            )}
            {/\d[/.]\d+[/.]\d/.test(sought) && <li>Write the month as a word, such as 14 Mar 2024.</li>}
            <li>Or close this and look in its drawer.</li>
          </ul>
        )}
        <p className="search-keys" aria-hidden="true">
          <span><kbd>↑</kbd> <kbd>↓</kbd> Move</span>
          <span><kbd>↵</kbd> Look</span>
          <span><kbd>Esc</kbd> Close</span>
        </p>
      </div>
    </div>
  );
}
