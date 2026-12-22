import { useEffect, useRef, useState, type KeyboardEvent } from 'react';
import { listShelf, type FileView, type Shelf } from '../../lib/ipc';
import { formatDate, titleFromFilename } from '../desk/format';
import { PageCanvas, PDF_UNAVAILABLE } from '../desk/PageCanvas';
import { useMissing } from '../desk/useMissing';

interface Props {
  shelf: Shelf;
  /** Read the drawer again when this changes, as after Undo. */
  count: number;
  onLook: (id: number, withText?: boolean) => void;
  onBack: () => void;
}

/** One drawer, opened: its papers by year, newest first. The engine gives them in that order. */
export function ShelfView({ shelf, count, onLook, onBack }: Props) {
  const [files, setFiles] = useState<FileView[] | null | undefined>(undefined);
  const [at, setAt] = useState(0);
  const { missing, remember } = useMissing();
  const list = useRef<HTMLDivElement>(null);
  const back = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    let live = true;
    listShelf(shelf)
      .then((found) => live && setFiles(found))
      .catch(() => live && setFiles(null));
    return () => {
      live = false;
    };
  }, [shelf, count]);
  useEffect(() => {
    setFiles(undefined);
    setAt(0);
    back.current?.focus();
  }, [shelf]);

  useEffect(() => {
    list.current?.querySelector<HTMLElement>('[aria-selected="true"]')?.focus();
  }, [files, at]);

  const current = files?.[Math.min(at, files.length - 1)];
  const keys = (event: KeyboardEvent) => {
    const by = event.key === 'ArrowDown' || event.key === 'j' ? 1 : event.key === 'ArrowUp' || event.key === 'k' ? -1 : 0;
    if (by && !event.metaKey && !event.ctrlKey) {
      event.preventDefault();
      setAt((i) => Math.max(0, Math.min((files?.length ?? 1) - 1, i + by)));
    } else if ((event.key === 'Enter' || event.key === ' ') && current) {
      event.preventDefault();
      if (!event.repeat) onLook(current.id);
    } else return;
    event.stopPropagation();
  };

  return (
    <div className={`shelfview p-${shelf.toLowerCase()}`}>
      <div className="viewhead">
        <button ref={back} type="button" className="tb" onClick={onBack}>Back to desk <kbd>Esc</kbd></button>
        <h1>{shelf}</h1>
        {files && <span className="mono">{files.length === 1 ? '1 paper' : `${files.length} papers`}</span>}
      </div>
      {files === null && <p className="shelf-empty">Ligpit couldn’t read this drawer. Your files are unchanged.</p>}
      {files?.length === 0 && (
        <div className="shelf-empty">
          <h2>Nothing in {shelf} yet.</h2>
          <p>File a paper here and it will be waiting for you.</p>
        </div>
      )}
      {!!files?.length && (
        <div className="shelf-body">
          <div ref={list} className="shelf-list" role="listbox" aria-label={`Papers in ${shelf}`} onKeyDown={keys}>
            {files.map((file, i) => (
              <div key={file.id}>
                {file.year !== files[i - 1]?.year && <h2 role="presentation">{file.year ?? 'No year'}</h2>}
                <div role="option" tabIndex={i === at ? 0 : -1} aria-selected={i === at} className="shelf-row" onClick={() => setAt(i)} onDoubleClick={() => onLook(file.id)}>
                  <PageCanvas file={file} maxPx={240} width={40} height={52} onMissing={(code) => remember(file.id, code)} />
                  <span>
                    <b>{titleFromFilename(file.filename)}</b>
                    <small className="mono">{file.date && formatDate(file.date)}</small>
                    {missing[file.id] === 'pdfUnavailable' && <small>{PDF_UNAVAILABLE}</small>}
                  </span>
                </div>
              </div>
            ))}
          </div>
          {current && (
            <>
              <button type="button" className="shelf-paper" aria-label={`Look closer at ${titleFromFilename(current.filename)}`} onClick={() => onLook(current.id)}>
                <PageCanvas key={current.id} file={current} maxPx={1400} width={340} height={400} first onMissing={(code) => remember(current.id, code)} />
              </button>
              <div className="shelf-say">
                <p className="sentence">
                  {titleFromFilename(current.filename)} is in <span className="chip on">{shelf}</span>
                  {current.date ? `, dated ${formatDate(current.date)}.` : '.'}
                </p>
                <p className="mono fine">{current.path}</p>
                <button type="button" className="secondary" onClick={() => onLook(current.id)}>Look closer</button>
                <button type="button" className="secondary" onClick={() => onLook(current.id, true)}>Show the text</button>
              </div>
            </>
          )}
        </div>
      )}
    </div>
  );
}
