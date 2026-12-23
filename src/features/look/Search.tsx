import { useEffect, useRef, useState, type KeyboardEvent, type ReactNode, type UIEvent } from 'react';
import { errorCode, getFile, search, type FileView, type SearchCorrection, type SearchResult, type Shelf } from '../../lib/ipc';
import { isGone, PageCanvas, PDF_UNAVAILABLE } from '../desk/PageCanvas';
import { useMissing } from '../desk/useMissing';
import { formatDate, safeName, titleFromFilename } from '../desk/format';
import { dateIn, dateRange, snippetParts, titleParts } from './snippet';
import { useLayer } from './useLayer';
import { rememberName } from './names';
import './search.css';

const WAIT_MS = 120;
const GONE = 'This file is no longer in its folder.';

interface Answer {
  query: string;
  results: SearchResult[] | null;
  total: number;
  groups: { dated: number; names: number; words: number };
  correction: SearchCorrection | null;
  loadingMore: boolean;
}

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
  const [answer, setAnswer] = useState<Answer | null>(null);
  const [active, setActive] = useState(0);
  const { missing, remember } = useMissing();
  const field = useRef<HTMLInputElement>(null);
  const generation = useRef(0);
  const moreInFlight = useRef(false);
  const advanceAfterMore = useRef(false);
  const asked = query.trim();

  useEffect(() => {
    generation.current += 1;
    const current = generation.current;
    moreInFlight.current = false;
    advanceAfterMore.current = false;
    if (!asked) return;
    let live = true;
    const timer = setTimeout(() => {
      const date = dateIn(asked);
      const range = date ? dateRange(date.iso) : null;
      const request = search(asked, range ? { typedDate: range } : {});
      request.then((found) => {
        if (!live || generation.current !== current) return;
        found.results.forEach((r) => rememberName(r.id, r.filename));
        setAnswer({
          query: asked,
          results: found.results,
          total: found.total,
          groups: found.groups,
          correction: found.correction ?? null,
          loadingMore: false,
        });
        setActive(0);
      }).catch(() => {
        if (!live || generation.current !== current) return;
        setAnswer({
          query: asked,
          results: null,
          total: 0,
          groups: { dated: 0, names: 0, words: 0 },
          correction: null,
          loadingMore: false,
        });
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
  const loaded = shown?.results ?? [];
  const counts = shown?.groups ?? { dated: 0, names: 0, words: 0 };
  const dated = loaded.slice(0, counts.dated);
  const names = loaded.slice(counts.dated, counts.dated + counts.names);
  const words = loaded.slice(counts.dated + counts.names);
  const rows = shown ? loaded : recent;
  const canLoadMore = !!asked && !busy && !!shown?.results && shown.query === asked && shown.results.length < shown.total;

  const loadMore = () => {
    if (!canLoadMore || !shown?.results || moreInFlight.current) return;
    const base = shown.results;
    const gen = generation.current;
    moreInFlight.current = true;
    setAnswer((previous) => previous && previous.query === asked ? { ...previous, loadingMore: true } : previous);
    const date = dateIn(asked);
    const range = date ? dateRange(date.iso) : null;
    const request = search(asked, { ...(range ? { typedDate: range } : {}), offset: base.length });
    request.then((page) => {
      if (generation.current !== gen) return;
      moreInFlight.current = false;
      const known = new Set(base.map((r) => r.id));
      const fresh = page.results.filter((r) => !known.has(r.id));
      fresh.forEach((r) => rememberName(r.id, r.filename));
      setAnswer((previous) => previous && previous.query === asked ? {
        ...previous,
        results: [...base, ...fresh],
        total: page.total,
        groups: page.groups,
        correction: page.correction ?? previous.correction,
        loadingMore: false,
      } : previous);
      if (advanceAfterMore.current) {
        advanceAfterMore.current = false;
        if (fresh.length > 0) {
          setActive((current) => current === base.length - 1
            ? Math.min(current + 1, base.length + fresh.length - 1)
            : current);
        }
      }
    }).catch(() => {
      if (generation.current !== gen) return;
      moreInFlight.current = false;
      advanceAfterMore.current = false;
      setAnswer((previous) => previous && previous.query === asked ? { ...previous, loadingMore: false } : previous);
    });
  };

  const activeId = rows[active]?.id;
  useEffect(() => {
    if (activeId !== undefined) document.getElementById(`hit-${activeId}`)?.scrollIntoView?.({ block: 'nearest' });
  }, [active, activeId]);

  const keys = (event: KeyboardEvent) => {
    if (event.key === 'Escape') onClose();
    else if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault();
      if (event.key === 'ArrowUp') {
        advanceAfterMore.current = false;
        setActive(Math.max(0, active - 1));
      } else if (active + 1 < rows.length) {
        advanceAfterMore.current = false;
        setActive(active + 1);
      } else if (canLoadMore) {
        advanceAfterMore.current = true;
        loadMore();
      } else {
        setActive(Math.max(0, Math.min(rows.length - 1, active)));
      }
    } else if (event.key === 'Enter' && !event.repeat && !busy && rows[active]) {
      event.preventDefault();
      onOpen(rows[active]!.id);
    }
  };
  const onScroll = (event: UIEvent<HTMLDivElement>) => {
    const el = event.currentTarget;
    if (el.scrollHeight - el.scrollTop - el.clientHeight < 80) loadMore();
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

  const group = (label: string, list: SearchResult[], from: number, total: number, byDate = false) =>
    list.length > 0 && (
      <div role="group" aria-label={label}>
        <h2 aria-hidden="true">{label} · {total}</h2>
        {list.map((r, i) => found(r, from + i, byDate))}
      </div>
    );

  const count = shown?.total === 1 ? '1 file' : `${shown?.total ?? 0} files`;
  const nothing = !!shown?.results && !rows.length;
  const status = !asked ? 'Type a name, a store or any word on the page.'
    : !shown ? ''
      : !shown.results ? 'Search isn’t ready. Your files are unchanged. Try again in a moment.'
        : !rows.length ? `No files match “${sought}”. Try fewer words, or part of a name.`
          : `${count}. Arrows to move, Enter to look.`;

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
            generation.current += 1;
            moreInFlight.current = false;
            advanceAfterMore.current = false;
            setQuery(event.target.value);
            onQuery(event.target.value);
            setActive(0);
          }}
        />
        {indexing && <p className="search-note">Still indexing your files. Results may be incomplete.</p>}
        <div id="hits" role="listbox" aria-label="Results" aria-busy={busy} className="hits" onScroll={onScroll}>
          {!shown && recent.length > 0 && (
            <div role="group" aria-label="Recent">
              <h2 aria-hidden="true">Recent</h2>
              {recent.map((r, i) => row(r, i, r.title, r.date && formatDate(r.date)))}
            </div>
          )}
          {date && group(`Dated ${date.label}`, dated, 0, counts.dated, true)}
          {group('Names', names, dated.length, counts.names)}
          {group('Words inside', words, dated.length + names.length, counts.words)}
        </div>
        <p className={`search-state${!rows.length ? ' alone' : ''}`} role="status">
          {shown?.correction && (
            <>
              <span>Nothing has “{shown.correction.typed}”. These have “{shown.correction.used}”.</span>{' '}
            </>
          )}
          {status && <span>{status}</span>}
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
