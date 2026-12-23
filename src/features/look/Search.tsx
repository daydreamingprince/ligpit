import { useEffect, useRef, useState, type KeyboardEvent } from 'react';
import { getFile, search, type FileView, type SearchResult, type Shelf } from '../../lib/ipc';
import { PageCanvas, PDF_UNAVAILABLE } from '../desk/PageCanvas';
import { useMissing } from '../desk/useMissing';
import { formatDate, titleFromFilename } from '../desk/format';
import { snippetParts, titleParts } from './snippet';
import { useLayer } from './useLayer';
import { rememberName } from './names';
import './search.css';

const WAIT_MS = 120;

/** A paper filed since the app was opened. */
export interface Recent {
  id: number;
  title: string;
  shelf: Shelf | null;
}

interface Props {
  /** Newest first. Shown before anything is typed. */
  recent: Recent[];
  /** The words searched for last time, kept and selected. */
  last: string;
  onQuery: (query: string) => void;
  indexing: boolean;
  onOpen: (id: number) => void;
  onClose: () => void;
  /** Changes when a paper is turned, moved or renamed, so its picture is read again. */
  revision?: number;
}

const place = (r: SearchResult) =>
  [r.shelf ? [r.shelf, r.year].filter(Boolean).join(' / ') : 'On your desk', r.date && formatDate(r.date)]
    .filter(Boolean)
    .join(' · ');

/** The small picture of a result's first page. A picture the desk already decoded is reused. */
function Thumb({ id, revision, onMissing }: { id: number; revision?: number; onMissing: (id: number, code: string | null) => void }) {
  const [file, setFile] = useState<FileView | null>(null);
  useEffect(() => {
    let live = true;
    getFile(id).then((found) => live && setFile(found)).catch(() => {});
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

export function Search({ recent, last, onQuery, indexing, onOpen, onClose, revision }: Props) {
  const [query, setQuery] = useState(last);
  // The answer is kept with its question, so an old one is never shown under new words.
  const [answer, setAnswer] = useState<{ query: string; results: SearchResult[] | null } | null>(null);
  const [active, setActive] = useState(0);
  const { missing, remember } = useMissing();
  const field = useRef<HTMLInputElement>(null);
  const asked = query.trim();

  useEffect(() => {
    if (!asked) return;
    let live = true;
    const timer = setTimeout(() => {
      search(asked)
        .catch(() => null)
        .then((results) => {
          if (!live) return;
          results?.forEach((r) => rememberName(r.id, r.filename));
          setAnswer({ query: asked, results });
          setActive(0);
        });
    }, WAIT_MS);
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [asked]);

  const current = asked && answer?.query === asked ? answer : null;
  const names = current?.results?.filter((r) => r.nameMatch) ?? [];
  const words = current?.results?.filter((r) => !r.nameMatch) ?? [];
  const rows = asked ? [...names, ...words] : recent;

  useEffect(() => {
    document.getElementById(`hit-${rows[active]?.id}`)?.scrollIntoView?.({ block: 'nearest' });
  }, [active, rows]);

  const keys = (event: KeyboardEvent) => {
    if (event.key === 'Escape') onClose();
    else if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault();
      setActive(Math.max(0, Math.min(rows.length - 1, active + (event.key === 'ArrowDown' ? 1 : -1))));
    } else if (event.key === 'Enter' && !event.repeat && rows[active]) {
      event.preventDefault();
      onOpen(rows[active]!.id);
    }
  };
  const layer = useLayer(keys);
  useEffect(() => {
    field.current?.focus();
    field.current?.select();
  }, []);

  const row = (r: { id: number; shelf: Shelf | null }, at: number, title: string, where: string | null, snippet?: string) => {
    const unavailable = missing[r.id] === 'pdfUnavailable';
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
        <span className="hit-title">
          {titleParts(title, asked).map((part, i) => (part.marked ? <mark key={i}>{part.text}</mark> : part.text))}
        </span>
        <span className="hit-place mono">{where}</span>
        {snippet && (
          <span className="hit-words">
            {snippetParts(snippet).map((part, i) => (part.marked ? <mark key={i}>{part.text}</mark> : part.text))}
          </span>
        )}
        {unavailable && <span className="hit-note">{PDF_UNAVAILABLE}</span>}
      </div>
    );
  };

  const group = (label: string, list: SearchResult[], from: number) =>
    list.length > 0 && (
      <div role="group" aria-label={label}>
        <h2 aria-hidden="true">{label}</h2>
        {list.map((r, i) => row(r, from + i, titleFromFilename(r.filename), place(r), r.matchedIn === 'name' ? '' : r.snippet))}
      </div>
    );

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
        <div id="hits" role="listbox" aria-label="Results" className="hits">
          {!asked && recent.length > 0 && (
            <div role="group" aria-label="Recent">
              <h2 aria-hidden="true">Recent</h2>
              {recent.map((r, i) => row(r, i, r.title, r.shelf))}
            </div>
          )}
          {asked && group('Names', names, 0)}
          {asked && group('Words inside', words, names.length)}
        </div>
        <p className={`search-state${!rows.length ? ' alone' : ''}`} role="status">
          {!asked ? 'Type a name, a store or any word on the page.'
          : !current ? ''
          : !current.results ? 'Search isn’t ready. Your files are unchanged. Try again in a moment.'
          : !rows.length ? `No files match “${asked}”. Try fewer words, or part of a name.`
          : `${rows.length === 1 ? '1 file' : `${rows.length} files`}. Arrows to move, Enter to look.`}
        </p>
        <p className="search-keys" aria-hidden="true">
          <span><kbd>↑</kbd> <kbd>↓</kbd> Move</span>
          <span><kbd>↵</kbd> Look</span>
          <span><kbd>Esc</kbd> Close</span>
        </p>
      </div>
    </div>
  );
}
