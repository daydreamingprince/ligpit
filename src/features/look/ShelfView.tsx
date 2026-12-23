import { useEffect, useRef, useState, type KeyboardEvent } from 'react';
import { errorCode, listShelf, SHELVES, type FileView, type Shelf } from '../../lib/ipc';
import { formatDate, titleFromFilename } from '../desk/format';
import { PageCanvas, PDF_UNAVAILABLE } from '../desk/PageCanvas';
import { useMissing } from '../desk/useMissing';
import { WoodGrain } from '../desk/WoodGrain';
import { useDesk, type DeskStore } from '../desk/deskStore';
import { FiledSentence } from './FiledSentence';
import { rememberName } from './names';
import './actions.css';
import './drawer.css';

/** How far each key moves through a drawer. Home and End are further than any drawer is long. */
const STEPS: Record<string, number> = {
  ArrowDown: 1, j: 1, ArrowUp: -1, k: -1, PageDown: 10, PageUp: -10, End: 1e9, Home: -1e9,
};

/** The papers in runs of one year, keeping each paper's place in the whole drawer. */
function byYear(files: FileView[]) {
  const years: { year: number | null; papers: { file: FileView; i: number }[] }[] = [];
  files.forEach((file, i) => {
    const last = years[years.length - 1];
    if (last && last.year === file.year) last.papers.push({ file, i });
    else years.push({ year: file.year, papers: [{ file, i }] });
  });
  return years;
}

interface Props {
  shelf: Shelf;
  store: DeskStore;
  /** Read the drawer again when this changes, as after Undo. */
  count: number;
  onLook: (id: number, withText?: boolean) => void;
  onBack: () => void;
}

/** One drawer, opened: its papers by year, newest first. The engine gives them in that order. */
export function ShelfView({ shelf, store, count, onLook, onBack }: Props) {
  const [files, setFiles] = useState<FileView[] | null | undefined>(undefined);
  const [at, setAt] = useState(0);
  const { missing, remember } = useMissing();
  const list = useRef<HTMLDivElement>(null);
  const view = useRef<HTMLDivElement>(null);

  const { touched } = useDesk(store);
  const [leaving, setLeaving] = useState<number | null>(null);
  // The paper to keep hold of when the drawer is read again.
  const held = useRef<number | null>(null);
  const wanted = useRef(true);
  const seen = useRef(touched.n);

  useEffect(() => {
    setFiles(undefined);
    setAt(0);
    held.current = null;
    wanted.current = true;
    view.current?.focus();
  }, [shelf]);

  useEffect(() => {
    let live = true;
    const changed = touched.n !== seen.current;
    seen.current = touched.n;
    listShelf(shelf)
      .then((found) => {
        if (!live) return;
        found.forEach((f) => rememberName(f.id, f.filename));
        // A word being typed belongs to the paper in front, so that one stays.
        const typing = !!document.activeElement?.closest('.shelfview [role="textbox"]');
        const want = changed && !typing ? touched.id : held.current;
        const index = found.findIndex((f) => f.id === want);
        setAt((now) => (index >= 0 ? index : Math.max(0, Math.min(now, found.length - 1))));
        // Focus follows the paper that Undo brings back.
        const now = document.activeElement;
        if (changed && (list.current?.contains(now) || now?.matches('body, .win'))) wanted.current = true;
        setFiles(found);
        setLeaving(null);
      })
      .catch((error: unknown) => {
        if (!live) return;
        setFiles(null);
        if (errorCode(error) === 'vaultMissing') void store.checkFolder();
      });
    return () => {
      live = false;
    };
  }, [shelf, count, touched.n]);

  // A date change or an Undo can carry the chosen paper out of sight.
  useEffect(() => {
    list.current?.querySelector('[aria-selected="true"]')?.scrollIntoView?.({ block: 'nearest' });
  }, [files, at]);

  // The paper takes the room there is, so a short window never cuts it off.
  const [room, setRoom] = useState<HTMLElement | null>(null);
  const [size, setSize] = useState({ width: 356, height: 456 });
  useEffect(() => {
    if (!room || typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(() => setSize({ width: room.clientWidth, height: room.clientHeight }));
    observer.observe(room);
    return () => observer.disconnect();
  }, [room]);
  const toRow = () => list.current?.querySelector<HTMLElement>('[aria-selected="true"]')?.focus();
  useEffect(() => {
    if (!wanted.current || !files) return;
    wanted.current = false;
    if (files.length) toRow();
    else view.current?.focus();
  }, [files, at]);

  const leave = async (id: number) => {
    setLeaving(id);
    wanted.current = true;
    const still = window.matchMedia?.('(prefers-reduced-motion: reduce)').matches;
    if (!still) await new Promise((done) => setTimeout(done, 300));
  };

  const current = files?.[Math.min(at, files.length - 1)];
  held.current = current?.id ?? held.current;
  const keys = (event: KeyboardEvent) => {
    const by = STEPS[event.key] ?? 0;
    if (by && !event.metaKey && !event.ctrlKey) {
      event.preventDefault();
      wanted.current = true;
      setAt((i) => Math.max(0, Math.min((files?.length ?? 1) - 1, i + by)));
    } else if ((event.key === 'Enter' || event.key === ' ') && current) {
      event.preventDefault();
      if (!event.repeat) onLook(current.id);
    } else return;
    event.stopPropagation();
  };

  return (
    <div ref={view} className={`shelfview p-${shelf.toLowerCase()}`} role="region" aria-label={`${shelf} drawer`} tabIndex={-1}>
      <div className="viewhead">
        <button type="button" className="tb" onClick={onBack}>Back to desk <kbd>Esc</kbd></button>
        <h1>{shelf}</h1>
        {files && <span className="mono">{files.length === 1 ? '1 paper' : `${files.length} papers`}</span>}
      </div>
      <div className="tray">
        <WoodGrain seed={SHELVES.indexOf(shelf) + 1} />
        <div className="tray-floor">
          {files === null && <p className="shelf-empty">Ligpit couldn’t read this drawer. Your files are unchanged. Go back to the desk and open it again.</p>}
          <div className="shelf-status" role="status">
            {files?.length === 0 && (
              <div className="shelf-empty">
                <h2>Nothing in {shelf} yet.</h2>
                <p>Papers you file in this drawer show here.</p>
              </div>
            )}
          </div>
          {!!files?.length && (
            <div className="shelf-body">
              <div className="shelf-index">
                <div ref={list} className="shelf-list" role="listbox" aria-label={`Papers in ${shelf}`} onKeyDown={keys}>
                  {byYear(files).map(({ year, papers }) => (
                    <div key={`${year}-${papers[0]!.i}`} role="group" aria-label={year === null ? 'No year' : String(year)}>
                      <h2 aria-hidden="true">
                        {year ?? 'No year'} <span className="mono">{papers.length}</span>
                      </h2>
                      {papers.map(({ file, i }) => (
                        <div key={file.id} role="option" tabIndex={i === at ? 0 : -1} aria-selected={i === at} className={`shelf-row${leaving === file.id ? ' leaving' : ''}`} onClick={() => setAt(i)} onDoubleClick={() => onLook(file.id)}>
                          <PageCanvas file={file} maxPx={240} width={40} height={52} crop={0.5} onMissing={(code) => remember(file.id, code)} />
                          <span>
                            <b>{titleFromFilename(file.filename)}</b>
                            <small className="mono">{file.date && formatDate(file.date)}</small>
                            {missing[file.id] === 'pdfUnavailable' && <small>{PDF_UNAVAILABLE}</small>}
                          </span>
                        </div>
                      ))}
                    </div>
                  ))}
                </div>
                {files.length > 1 && (
                  <p className="shelf-at">
                    <span className="mono">{Math.min(at, files.length - 1) + 1} of {files.length}</span>
                    {files.length > 10 && <span>Page Up and Page Down jump 10</span>}
                  </p>
                )}
              </div>
              {current && (
                <>
                  <button ref={setRoom} type="button" className={`shelf-paper${leaving === current.id ? ' leaving' : ''}`} aria-label={`Look closer at ${titleFromFilename(current.filename)}`} onClick={() => onLook(current.id)}>
                    <PageCanvas key={current.id} file={current} maxPx={1400} crop={0.4} width={Math.max(120, Math.min(340, size.width - 16))} height={Math.max(120, Math.min(440, size.height - 16))} first onMissing={(code) => remember(current.id, code)} />
                  </button>
                  <FiledSentence key={current.id} file={current} store={store} onLook={onLook} onLeave={leave} onDone={toRow} />
                </>
              )}
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
