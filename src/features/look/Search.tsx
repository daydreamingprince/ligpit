import { memo, useCallback, useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent, type UIEvent } from 'react';
import { errorCode, getFile, search, type FileView, type ReadingState, type SearchCorrection, type SearchResult, type Shelf } from '../../lib/ipc';
import { isGone, PageCanvas, PDF_UNAVAILABLE } from '../desk/PageCanvas';
import { useMissing } from '../desk/useMissing';
import { formatDate, safeName, titleFromFilename } from '../desk/format';
import { dateIn, dateRange, snippetParts, titleParts } from './snippet';
import { useLayer } from './useLayer';
import { rememberName } from './names';
import './search.css';

// Only long enough to skip a search for a letter that is followed at once by another.
const WAIT_MS = 60;
const PART = 30;
/** The most the core gives in one answer. */
const MOST = 1000;
const GONE = 'This file is no longer in its folder.';
/** Why the words inside a paper could not have matched. A paper that was read needs no word about it. */
const UNREAD: Record<Exclude<ReadingState, 'done'>, [byName: string, byDate: string]> = {
  waiting: ['Not read yet, so only its name can match.', 'Not read yet.'],
  reading: ['Being read now. Only its name can match so far.', 'Being read now.'],
  couldNotRead: ['Its words could not be read. Only its name can match.', 'Its words could not be read.'],
};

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
  onOpen: (id: number, result?: SearchResult) => void;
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

const marks = (parts: { text: string; marked: boolean }[]) =>
  parts.map((part, i) => (part.marked ? <mark key={i}>{part.text}</mark> : part.text));

interface RowProps {
  id: number;
  shelf: Shelf | null;
  title: string;
  /** The words on screen were found with. */
  sought: string;
  selected: boolean;
  day?: string | number | null;
  /** The match is this paper's date. */
  byDate?: boolean;
  /** Present for a search result, absent before anything is typed. */
  result?: SearchResult;
  code: string | null;
  revision?: number;
  onMissing: (id: number, code: string | null) => void;
  onOpen: (id: number, result?: SearchResult) => void;
}

/** What matched, in a few words, under the title. */
function reason(r: SearchResult, title: string, sought: string, byDate: boolean) {
  if (r.matchedIn !== 'name' && r.snippet) return { label: r.nameMatch ? 'Also on the page:' : 'On the page:', parts: snippetParts(r.snippet) };
  // A name can match on a part the title leaves out, so the whole file name is shown.
  if (byDate || titleParts(title, sought).some((part) => part.marked)) return null;
  // With one or two letters the core matches mid-word and marks the file name itself.
  return { label: 'File name:', parts: sought.length <= 2 ? snippetParts(r.snippet) : titleParts(safeName(r.filename), sought) };
}

const Row = memo(function Row({ id, shelf, title, sought, selected, day, byDate = false, result, code, revision, onMissing, onOpen }: RowProps) {
  const note = isGone(code) || result?.missing ? GONE : code === 'pdfUnavailable' ? PDF_UNAVAILABLE : null;
  const why = result ? reason(result, title, sought, byDate) : null;
  // Only when it helps: the paper was not found by its words and could not have been.
  const unread = result && result.readingState !== 'done' && (byDate || result.matchedIn === 'name')
    ? UNREAD[result.readingState][byDate ? 1 : 0]
    : null;
  return (
    <div
      id={`hit-${id}`}
      role="option"
      aria-selected={selected}
      className={`hit p-${(shelf ?? 'none').toLowerCase()}`}
      onMouseDown={(event) => event.preventDefault()}
      onClick={() => onOpen(id, result)}
    >
      <i aria-hidden="true" />
      <Thumb id={id} revision={revision} onMissing={onMissing} />
      <span className="hit-title" title={title}>{marks(titleParts(title, sought))}</span>
      <span className="hit-place">
        <span className="hit-drawer">{shelf ?? 'On your desk'}</span>{' '}
        {day && <span className="hit-date mono">{byDate ? <mark>{day}</mark> : day}</span>}
      </span>
      {why && (
        <span className="hit-words">
          <span className="hit-why">{why.label}</span> {marks(why.parts)}
        </span>
      )}
      {unread && <span className="hit-state">{unread}</span>}
      {note && <span className="hit-note">{note}</span>}
    </div>
  );
});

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
  const list = useRef<HTMLDivElement>(null);
  const activeRef = useRef<number | undefined>(undefined);
  const openRef = useRef(onOpen);
  openRef.current = onOpen;
  const openPaper = useCallback((id: number, result?: SearchResult) => {
    if (result?.path.startsWith('QR Codes/')) openRef.current(id, result);
    else openRef.current(id);
  }, []);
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
    const before = shown;
    const base = shown.results;
    const gen = generation.current;
    moreInFlight.current = true;
    setAnswer((previous) => previous && previous.query === asked ? { ...previous, loadingMore: true } : previous);
    const typed = dateIn(asked);
    const range = typed ? dateRange(typed.iso) : null;
    const options = range ? { typedDate: range } : {};
    const next = async () => {
      const page = await search(asked, { ...options, offset: base.length });
      const same = page.total === before.total
        && JSON.stringify([page.groups, page.correction ?? null]) === JSON.stringify([before.groups, before.correction]);
      if (same) {
        const known = new Set(base.map((r) => r.id));
        return { page, results: [...base, ...page.results.filter((r) => !known.has(r.id))] };
      }
      // Papers changed since the first part, so the two do not fit together: read the whole list again.
      const whole = await search(asked, { ...options, limit: Math.min(MOST, base.length + PART) });
      return { page: whole, results: whole.results };
    };
    next().then(({ page, results }) => {
      if (generation.current !== gen) return;
      moreInFlight.current = false;
      results.forEach((r) => rememberName(r.id, r.filename));
      setAnswer((previous) => previous && previous.query === asked ? {
        ...previous,
        results,
        total: page.total,
        groups: page.groups,
        correction: page.correction ?? null,
        loadingMore: false,
      } : previous);
      // The same paper stays picked, or the one after it when Down asked for this part.
      const step = advanceAfterMore.current ? 1 : 0;
      advanceAfterMore.current = false;
      const picked = results.findIndex((r) => r.id === activeRef.current);
      setActive((current) => Math.max(0, Math.min(results.length - 1, picked < 0 ? current : picked + step)));
    }).catch(() => {
      if (generation.current !== gen) return;
      moreInFlight.current = false;
      advanceAfterMore.current = false;
      setAnswer((previous) => previous && previous.query === asked ? { ...previous, loadingMore: false } : previous);
    });
  };

  const activeId = rows[active]?.id;
  activeRef.current = activeId;
  // A new answer is read from its top.
  useLayoutEffect(() => {
    if (list.current) list.current.scrollTop = 0;
  }, [shown?.query]);
  useEffect(() => {
    if (activeId !== undefined) document.getElementById(`hit-${activeId}`)?.scrollIntoView?.({ block: 'nearest' });
  }, [active, activeId]);

  const keys = (event: KeyboardEvent) => {
    // While a word is being composed, its keys belong to the input method. The macOS web view says 229.
    if (event.nativeEvent.isComposing || event.keyCode === 229) return;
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
      const row = rows[active]!;
      if ('path' in row) openPaper(row.id, row);
      else onOpen(row.id);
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

  const found = (r: SearchResult, at: number, byDate: boolean) => (
    <Row
      key={r.id}
      id={r.id}
      shelf={r.shelf}
      // A match on the file's name keeps the name, so the matched part can be seen.
      title={(!r.nameMatch && titles?.get(r.id)) || titleFromFilename(r.filename)}
      sought={sought}
      selected={at === active}
      day={r.date ? formatDate(r.date) : r.year}
      byDate={byDate}
      result={r}
      code={missing[r.id] ?? null}
      revision={revision}
      onMissing={remember}
      onOpen={openPaper}
    />
  );

  const group = (label: string, list: SearchResult[], from: number, total: number, byDate = false) =>
    list.length > 0 && (
      <div role="group" aria-label={label}>
        <h2 aria-hidden="true">{label} · {total}</h2>
        {list.map((r, i) => found(r, from + i, byDate))}
      </div>
    );

  const count = shown?.total === 1 ? '1 paper' : `${shown?.total ?? 0} papers`;
  const nothing = !!shown?.results && !rows.length;
  const more = !!shown?.results && shown.results.length < shown.total;
  const status = !asked ? 'Type a name, a shop or any word on the page.'
    : !shown ? ''
      : !shown.results ? 'Search isn’t ready. Your files are unchanged. Try again in a moment.'
        : !rows.length ? `No papers match “${sought}”. Try fewer words, or part of a name.`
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
            const value = event.target.value;
            setQuery(value);
            onQuery(value);
            // A space before or after the words asks nothing new, so what is on its way still counts.
            if (value.trim() === asked) return;
            generation.current += 1;
            moreInFlight.current = false;
            advanceAfterMore.current = false;
            setActive(0);
          }}
        />
        {indexing && <p className="search-note">Still reading your files. Some may not show yet.</p>}
        <p className="search-close" role="status">
          {shown?.correction && `Nothing has “${shown.correction.typed}”. These have “${shown.correction.used}”.`}
        </p>
        <div ref={list} id="hits" role="listbox" aria-label="Results" aria-busy={busy} className="hits" onScroll={onScroll}>
          {!shown && recent.length > 0 && (
            <div role="group" aria-label="Recent">
              <h2 aria-hidden="true">Recent</h2>
              {recent.map((r, i) => (
                <Row
                  key={r.id}
                  id={r.id}
                  shelf={r.shelf}
                  title={r.title}
                  sought={sought}
                  selected={i === active}
                  day={r.date && formatDate(r.date)}
                  code={missing[r.id] ?? null}
                  revision={revision}
                  onMissing={remember}
                  onOpen={(id) => onOpen(id)}
                />
              ))}
            </div>
          )}
          {date && group(`Dated ${date.label}`, dated, 0, counts.dated, true)}
          {group('Names', names, dated.length, counts.names)}
          {group('Words inside', words, dated.length + names.length, counts.words)}
          {/* Where the next part arrives. It sits under the rows, so nothing above it moves. */}
          {more && (
            <p className="hits-more" aria-hidden="true">
              {shown.loadingMore ? 'Getting more…' : `${loaded.length} of ${shown.total} shown. Scroll for more.`}
            </p>
          )}
        </div>
        <p className={`search-state${!rows.length ? ' alone' : ''}`} role="status">
          {status && <span>{status}</span>}
        </p>
        {!asked && <p className="search-also">A date works too, such as March 2024.</p>}
        {nothing && (
          <ul className="search-tips" role="list" aria-label="What to try">
            {sought.length <= 2 ? (
              <li>
                {sought.length === 1 ? 'With one letter, only file names are searched.'
                  : /^\p{L}{2}$/u.test(sought) ? 'Two letters find only a whole word on a page, or part of a file name.'
                    : 'Only file names are searched for this.'}{' '}
                Type more.
              </li>
            ) : (
              <>
                <li>Type just the start of a word.</li>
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
