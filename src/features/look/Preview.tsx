import { useEffect, useRef, useState, type KeyboardEvent } from 'react';
import {
  errorCode, getFile, getPageCount, getPreviewText, onOcrProgress, readAgain, rotateFile, type FileView, type PreviewText,
} from '../../lib/ipc';
import { PageCanvas } from '../desk/PageCanvas';
import { safeName } from '../desk/format';
import { loadPage, pageKey } from '../desk/pageImages';
import { useSize } from '../desk/useSize';
import { isMac } from '../shell/platform';
import { refusal, type Deed } from './refusals';
import { useLayer } from './useLayer';
import './actions.css';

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
  /** The paper was turned or is being read again. */
  onChanged?: (file: FileView) => void;
}

const busy = (state: FileView['ocrState'] | PreviewText['state']) => state === 'queued' || state === 'running';

function TurnIcon({ left }: { left?: boolean }) {
  return (
    <svg className="i" viewBox="0 0 16 16" aria-hidden="true" focusable="false" style={left ? undefined : { transform: 'scaleX(-1)' }}>
      <path d="M3 3v4h4M3.5 7A5 5 0 118 13" />
    </svg>
  );
}

export function Preview({ id, withText, onClose, onChanged }: Props) {
  const [file, setFile] = useState<FileView | null>(null);
  const [gone, setGone] = useState(false);
  const [pages, setPages] = useState(1);
  const [page, setPage] = useState(0);
  const [zoom, setZoom] = useState(0);
  const [showText, setShowText] = useState(!!withText);
  const [text, setText] = useState<PreviewText | null>(null);
  const [said, setSaid] = useState('');
  // Quarter turns shown on screen that the page picture does not have yet, in degrees.
  const [turned, setTurned] = useState({ by: 0, scale: 1, moving: false });
  const [asking, setAsking] = useState(false);
  const [problem, setProblem] = useState<{ deed: Deed; text: string } | null>(null);
  const [version, setVersion] = useState(0);
  const line = useRef<Promise<unknown>>(Promise.resolve());
  const sheet = useRef<HTMLDivElement>(null);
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
    if (!showText) return;
    let live = true;
    getPreviewText(id)
      .catch((error: unknown): PreviewText => ({ id, state: errorCode(error) === 'needsPassword' ? 'needsPassword' : 'failed', text: '', engine: null, detail: null }))
      .then((found) => {
        // The words already read stay until there are new ones.
        if (live) setText((old) => (!found.text && busy(found.state) && old?.text ? { ...found, text: old.text } : found));
      });
    return () => {
      live = false;
    };
  }, [id, showText, version]);

  const path = file?.path;
  useEffect(() => {
    if (!path) return;
    let live = true;
    let stop: (() => void) | undefined;
    onOcrProgress((progress) => {
      if (!progress.files.some((f) => f.relPath === path)) return;
      getFile(id)
        .then((found) => {
          if (!live) return;
          setFile(found);
          setVersion((v) => v + 1);
          onChanged?.(found);
        })
        .catch(() => {});
    })
      .then((off) => (live ? (stop = off) : off()))
      .catch(() => {});
    return () => {
      live = false;
      stop?.();
    };
  }, [id, path, onChanged]);
  useEffect(() => {
    if (withText && text?.text) words.current?.focus();
  }, [withText, text]);

  const inTurn = (work: () => Promise<void>) => (line.current = line.current.then(work, work));

  const rotate = (clockwise: boolean) => {
    const step = clockwise ? 90 : -90;
    setProblem(null);
    setTurned((now) => {
      const by = now.by + step;
      const box = sheet.current?.querySelector<HTMLElement>('.page');
      let shrink = 1;
      if (box && by % 180 !== 0 && box.offsetWidth && box.offsetHeight) {
        const room = stage.current!;
        shrink = Math.min((room.clientWidth - 32) / box.offsetHeight, (room.clientHeight - 32) / box.offsetWidth);
      }
      return { by, scale: shrink, moving: true };
    });
    const settle = () => setTurned((now) => ({ by: now.by - step, scale: now.by === step ? 1 : now.scale, moving: false }));
    void inTurn(async () => {
      try {
        const result = await rotateFile(id, clockwise);
        // Have the turned picture ready, so the page does not blink.
        await loadPage(page ? `${pageKey(result)}#${page}` : pageKey(result), id, ZOOM[zoom]! > 1.5 ? 3200 : 1800, true, page);
        setFile(result);
        setVersion((v) => v + 1);
        onChanged?.(result);
      } catch (error) {
        setProblem({ deed: 'turned', text: refusal(errorCode(error), 'turned') });
      }
      settle();
    });
  };

  const reread = () => {
    if (asking) return;
    setAsking(true);
    setProblem(null);
    // The button goes away while reading, so focus moves to the words, or else the page.
    (words.current ?? stage.current)?.focus();
    void inTurn(async () => {
      try {
        const result = await readAgain(id);
        setFile(result);
        setVersion((v) => v + 1);
        onChanged?.(result);
      } catch (error) {
        setProblem({ deed: 'read again', text: refusal(errorCode(error), 'read again') });
      }
      setAsking(false);
    });
  };

  const turn = (by: number) => setPage((p) => Math.max(0, Math.min(pages - 1, p + by)));
  const bigger = (by: number) => setZoom((z) => Math.max(0, Math.min(ZOOM.length - 1, z + by)));

  const keys = (event: KeyboardEvent) => {
    const onButton = (event.target as Element).closest('button');
    if (event.repeat && onButton && (event.key === 'Enter' || event.key === ' ')) {
      event.preventDefault();
      return;
    }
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

  // A focused button that becomes disabled drops focus to the page; keep keys in the preview.
  useEffect(() => {
    const dialog = layer.ref.current;
    if (!dialog) return;
    const lost = (event: FocusEvent) => {
      if (event.relatedTarget) return;
      queueMicrotask(() => {
        if (dialog.isConnected && !dialog.contains(document.activeElement)) dialog.focus();
      });
    };
    dialog.addEventListener('focusout', lost);
    return () => dialog.removeEventListener('focusout', lost);
  }, [layer.ref]);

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
  const folder = safeName(file?.path.split('/').slice(0, -1).join('/') ?? '');
  const shownName = file ? safeName(file.filename) : '';
  const state = file?.ocrState;
  const now = asking || state === 'queued' ? 'Waiting to be read…' : state === 'running' ? 'Reading the text…' : '';
  const canRead = !!file && !now && !['needsPassword', 'unsupported', 'waiting'].includes(file.ocrState);
  const readButton = (className: string) =>
    canRead && <button type="button" className={className} onClick={reread}>Try reading again</button>;
  const readProblem = problem?.deed === 'read again' && <p className="preview-no in-text" role="alert">{problem.text}</p>;

  return (
    <div className="preview" role="dialog" aria-modal="true" aria-label={file ? shownName : 'Preview'} {...layer}>
      <header className="preview-head">
        <div className="preview-name">
          <h1>{shownName}</h1>
          <p className="mono">
            {folder}
            <span className="preview-now" role="status">{now && !showText && ` · ${now}`}</span>
          </p>
        </div>
        <button type="button" className="tb" disabled={page === 0} onClick={() => turn(-1)}>Previous page</button>
        <span className="mono" aria-live="polite">Page {page + 1} of {pages}</span>
        <button type="button" className="tb" disabled={page >= pages - 1} onClick={() => turn(1)}>Next page</button>
        <button type="button" className="tb" disabled={zoom === 0} onClick={() => bigger(-1)} aria-label="Zoom out">−</button>
        <span className="mono">{scale * 100}%</span>
        <button type="button" className="tb" disabled={zoom === ZOOM.length - 1} onClick={() => bigger(1)} aria-label="Zoom in">+</button>
        <span className="preview-turns">
          <button type="button" className="tb" disabled={!file} onClick={() => rotate(false)}><TurnIcon left />Turn left</button>
          <button type="button" className="tb" disabled={!file} onClick={() => rotate(true)}><TurnIcon />Turn right</button>
        </span>
        <button type="button" className="tb" aria-expanded={showText} onClick={() => setShowText(!showText)}>
          {showText ? 'Hide the text' : 'Show the text'}
        </button>
        <button type="button" className="secondary" onClick={onClose}>Close <kbd>Esc</kbd></button>
      </header>
      {problem?.deed === 'turned' && (
        <p className="preview-no" role="alert">
          {problem.text}
          <button type="button" className="tb" onClick={() => setProblem(null)}>Dismiss</button>
        </p>
      )}
      <div className="preview-body">
        <div className="preview-stage" ref={stage} tabIndex={0} role="region" aria-label="Page">
          {gone ? (
            <p>This file isn’t here any more. It may have been moved or renamed.</p>
          ) : file && (
            <div ref={sheet} className={`preview-turn${turned.moving ? ' moving' : ''}`} style={{ rotate: `${turned.by}deg`, scale: `${turned.scale}` }}>
              <PageCanvas file={file} page={page} maxPx={scale > 1.5 ? 3200 : 1800} width={Math.max(80, (width - 32) * scale)} height={Math.max(80, (height - 32) * scale)} first />
            </div>
          )}
        </div>
        {showText && (
          <aside className="preview-text" aria-label="Text">
            <div className="preview-text-head">
              <h2>Text</h2>
              {text?.text && <button type="button" className="tb" onClick={copy}>Copy all</button>}
            </div>
            {now && <p className="preview-now" role="status">{now}</p>}
            {!text ? null : text.text ? (
              <>
                <pre ref={words} tabIndex={0} className="mono">{text.text}</pre>
                {readProblem}
                {readButton('filed-link')}
              </>
            ) : (
              <>
                {!now && <p>{noText(text.state)}</p>}
                {readProblem}
                {text.state !== 'needsPassword' && text.state !== 'unsupported' && readButton('secondary')}
              </>
            )}
            <p className="fine" role="status">{said}</p>
          </aside>
        )}
      </div>
    </div>
  );
}
