import { useEffect, useRef, useState, type KeyboardEvent } from 'react';
import { errorCode, getFile, getPageCount, getPreviewText, type FileView, type PreviewText } from '../../lib/ipc';
import { PageCanvas } from '../desk/PageCanvas';
import { useSize } from '../desk/useSize';
import { isMac } from '../shell/platform';
import { useLayer } from './useLayer';

const ZOOM = [1, 1.5, 2, 3];

function noText(state: PreviewText['state']) {
  if (state === 'queued' || state === 'running' || state === 'waiting') return 'Still reading this one. The text will show here when it’s ready.';
  if (state === 'needsPassword') return 'This PDF needs its password, so Ligpit hasn’t read its text.';
  if (state === 'failed' || state === 'unsupported') return 'Ligpit couldn’t read this page.';
  return 'No words were found on this one.';
}

interface Props {
  id: number;
  /** Open with the words Ligpit read beside the page. */
  withText?: boolean;
  onClose: () => void;
}

export function Preview({ id, withText, onClose }: Props) {
  const [file, setFile] = useState<FileView | null>(null);
  const [gone, setGone] = useState(false);
  const [pages, setPages] = useState(1);
  const [page, setPage] = useState(0);
  const [zoom, setZoom] = useState(0);
  const [showText, setShowText] = useState(!!withText);
  const [text, setText] = useState<PreviewText | null>(null);
  const [said, setSaid] = useState('');
  const stage = useRef<HTMLDivElement>(null);
  const words = useRef<HTMLPreElement>(null);
  const { width, height } = useSize(stage, 700, 500);

  useEffect(() => {
    let live = true;
    getFile(id).then((f) => live && setFile(f)).catch(() => live && setGone(true));
    getPageCount(id).then((n) => live && setPages(Math.max(1, n))).catch(() => {});
    return () => {
      live = false;
    };
  }, [id]);

  useEffect(() => {
    if (!showText || text) return;
    let live = true;
    getPreviewText(id)
      .catch((error: unknown): PreviewText => ({ id, state: errorCode(error) === 'needsPassword' ? 'needsPassword' : 'failed', text: '', engine: null, detail: null }))
      .then((found) => live && setText(found));
    return () => {
      live = false;
    };
  }, [id, showText, text]);
  useEffect(() => {
    if (withText && text?.text) words.current?.focus();
  }, [withText, text]);

  const turn = (by: number) => setPage((p) => Math.max(0, Math.min(pages - 1, p + by)));
  const bigger = (by: number) => setZoom((z) => Math.max(0, Math.min(ZOOM.length - 1, z + by)));

  const keys = (event: KeyboardEvent) => {
    const onButton = (event.target as Element).closest('button');
    if (event.key === 'Escape' || (event.key === ' ' && !onButton)) {
      event.preventDefault();
      onClose();
    } else if (event.metaKey || event.ctrlKey || (event.target as Element).closest('pre')) return;
    else if (event.key === 'ArrowRight' || event.key === 'PageDown') turn(1);
    else if (event.key === 'ArrowLeft' || event.key === 'PageUp') turn(-1);
    else if (event.key === '+' || event.key === '=') bigger(1);
    else if (event.key === '-') bigger(-1);
    else if (event.key === '0') setZoom(0);
  };
  const layer = useLayer(keys);

  const copy = () => {
    const all = () => {
      const range = document.createRange();
      range.selectNodeContents(words.current!);
      window.getSelection()?.removeAllRanges();
      window.getSelection()?.addRange(range);
      setSaid(`Selected. Press ${isMac() ? '⌘C' : 'Ctrl C'} to copy.`);
    };
    if (!navigator.clipboard) all();
    else navigator.clipboard.writeText(text!.text).then(() => setSaid('Text copied.'), all);
  };

  const scale = ZOOM[zoom]!;
  const folder = file?.path.split('/').slice(0, -1).join('/');

  return (
    <div className="preview" role="dialog" aria-modal="true" aria-label={file ? file.filename : 'Preview'} {...layer}>
      <header className="preview-head">
        <div className="preview-name">
          <h1>{file?.filename}</h1>
          <p className="mono">{folder}</p>
        </div>
        <button type="button" className="tb" disabled={page === 0} onClick={() => turn(-1)}>Previous page</button>
        <span className="mono" aria-live="polite">Page {page + 1} of {pages}</span>
        <button type="button" className="tb" disabled={page >= pages - 1} onClick={() => turn(1)}>Next page</button>
        <button type="button" className="tb" disabled={zoom === 0} onClick={() => bigger(-1)} aria-label="Zoom out">−</button>
        <span className="mono">{scale * 100}%</span>
        <button type="button" className="tb" disabled={zoom === ZOOM.length - 1} onClick={() => bigger(1)} aria-label="Zoom in">+</button>
        <button type="button" className="tb" aria-expanded={showText} onClick={() => setShowText(!showText)}>
          {showText ? 'Hide the text' : 'Show the text'}
        </button>
        <button type="button" className="secondary" onClick={onClose}>Close <kbd>Esc</kbd></button>
      </header>
      <div className="preview-body">
        <div className="preview-stage" ref={stage} tabIndex={0} aria-label="Page">
          {gone ? (
            <p>This file isn’t here any more. It may have been moved or renamed.</p>
          ) : file && (
            <PageCanvas file={file} page={page} maxPx={scale > 1.5 ? 3200 : 1800} width={Math.max(80, (width - 32) * scale)} height={Math.max(80, (height - 32) * scale)} first />
          )}
        </div>
        {showText && (
          <aside className="preview-text" aria-label="Text">
            <div className="preview-text-head">
              <h2>Text</h2>
              {text?.text && <button type="button" className="tb" onClick={copy}>Copy all</button>}
            </div>
            {!text ? null : text.text ? <pre ref={words} tabIndex={0} className="mono">{text.text}</pre> : <p>{noText(text.state)}</p>}
            <p className="fine" role="status">{said}</p>
          </aside>
        )}
      </div>
    </div>
  );
}
