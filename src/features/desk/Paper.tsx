import { useEffect, useRef, useState, useSyncExternalStore } from 'react';
import type { FileView } from '../../lib/ipc';
import { RemoveButton } from '../remove/RemoveButton';
import { QrKeepButton } from './QrKeepButton';
import { Condition, TroubleStep, troubleOf } from '../intake/Condition';
import { RubberStamp } from '../intake/RubberStamp';
import { NOTES } from './messages';
import { loadPage, pageKey } from './pageImages';
import { isGone, PageCanvas } from './PageCanvas';
import { onTextSize, textSize } from '../shell/textSize';
import type { Paper as Model } from './paperModel';
import { useSize } from './useSize';

export const DESK_PX = 1400;

interface Props {
  paper: Model;
  /** The paper most likely to be next, read ahead so filing shows it at once. */
  next: FileView | null;
  pageCount: number | undefined;
  /** Opens the large preview. Until it exists the paper is only a picture. */
  onLookCloser?: (id: number) => void;
  /** The text reader is still getting ready: the note beside the paper says so. */
  preparing?: boolean;
  /** Papers the engine has queued behind this one. */
  queued?: number;
  /** A paper is being read again, at the person's request. */
  onChanged?: (file: FileView) => void;
  /** Puts a waiting picture with a readable code into QR Codes. */
  onKeepQr?: () => void;
  /** False while the window is hidden, so no reading ticker wakes the computer. */
  visible?: boolean;
}

/** After this long, one more line says the page is slow. */
const LATER_S = 20;

/** Counts the seconds this paper has been waited for. */
function useSeconds(running: boolean, id: number, visible: boolean) {
  const [seconds, setSeconds] = useState(0);
  const started = useRef<number | null>(null);
  useEffect(() => {
    started.current = running ? Date.now() : null;
    setSeconds(0);
  }, [running, id]);
  useEffect(() => {
    if (!running || !visible) {
      if (running && started.current !== null) setSeconds(Math.floor((Date.now() - started.current) / 1000));
      return;
    }
    const tick = () => setSeconds(Math.floor((Date.now() - (started.current ?? Date.now())) / 1000));
    tick();
    const timer = setInterval(tick, 1000);
    return () => clearInterval(timer);
  }, [running, id, visible]);
  return seconds;
}

/**
 * Under a page that is still being read: what is happening, and a count of seconds that keeps
 * moving, because the first reading after installing can take minutes.
 */
function Reading({ waiting, seconds, pdf }: { waiting: boolean; seconds: number; pdf: boolean }) {
  const time = seconds < 60 ? `${seconds} s` : `${Math.floor(seconds / 60)} min ${seconds % 60} s`;
  return (
    <figcaption className="reading-now">
      <b aria-hidden="true" />
      {waiting ? 'Waiting for its turn' : pdf ? 'Reading this PDF' : 'Reading this page'}
      {seconds >= 3 && <span className="mono"> {time}</span>}
    </figcaption>
  );
}

function slowLine(queued: number, pdf: boolean) {
  const key = pdf ? 'slowReadPdf' : 'slowRead';
  if (!queued) return NOTES[key];
  return queued === 1 ? NOTES[`${key}.one`] : NOTES[`${key}.more` as 'slowRead.more' | 'slowReadPdf.more'].replace('{n}', String(queued));
}

export function Paper({ paper, next, pageCount, onLookCloser, preparing, queued = 0, onChanged, onKeepQr, visible = true }: Props) {
  const stage = useRef<HTMLDivElement>(null);
  const { width, height } = useSize(stage, 500, 500);
  const pages = pageCount && pageCount > 1 ? pageCount : 0;
  // The lines under the page grow with the text, so the page leaves them that much more room.
  const words = useSyncExternalStore(onTextSize, textSize) / 100;

  useEffect(() => {
    if (next && next.ocrState !== 'unsupported') void loadPage(pageKey(next), next.id, DESK_PX);
  }, [next]);

  const reading = paper.state === 'reading';
  const pdf = paper.file.ext.toLowerCase() === 'pdf';
  const inQueue = paper.file.ocrState === 'queued';
  const seconds = useSeconds(reading, paper.id, visible);
  const later = reading && !inQueue && !preparing && seconds >= LATER_S;
  const trouble = troubleOf(paper.state);
  const [goneId, setGoneId] = useState<number | null>(null);
  const gone = goneId === paper.id;
  const about = gone ? NOTES.fileGone : paper.stateLine;
  const mark = reading ? (
    <>
      <span className="scan" aria-hidden="true" />
      <RubberStamp className="waits" />
    </>
  ) : (
    trouble && <Condition trouble={trouble} ext={paper.file.ext} />
  );

  const canKeepQr = !!onKeepQr
    && !paper.file.shelf
    && paper.file.path.startsWith('Inbox/')
    && paper.file.ext.toLowerCase() !== 'pdf'
    && paper.suggestion?.hasQrCode === true;

  const picture = (
    <PageCanvas file={paper.file} maxPx={DESK_PX} width={Math.max(40, width - 28)} height={Math.max(40, height - 22 - words * (30 + (gone ? 44 : 0) + (pages ? 26 : 0) + (reading ? 28 : 0) + (later ? 24 : 0) + (trouble ? 42 : 0)))} first onMissing={(code) => setGoneId(isGone(code) ? paper.id : null)} />
  );

  return (
    <div className="stage" ref={stage}>
      <figure className={`sheet-wrap${reading ? ' is-reading' : ''}`} key={paper.id}>
        {onLookCloser ? (
          <button type="button" className="sheet" data-keep-focus aria-label={`Look closer at ${paper.title}${about ? `. ${about}` : ''}`} onClick={() => onLookCloser(paper.id)}>
            {picture}
            {mark}
          </button>
        ) : (
          <div className="sheet" role="img" aria-label={paper.title}>
            {picture}
            {mark}
          </div>
        )}
        {reading && <Reading waiting={inQueue} seconds={seconds} pdf={pdf} />}
        <div role="status">{later && <p className="later">{slowLine(queued, pdf)}</p>}</div>
        {gone && <figcaption className="gone">{NOTES.fileGone}</figcaption>}
        {trouble && !gone && <TroubleStep key={paper.id} trouble={trouble} id={paper.id} ext={paper.file.ext} onChanged={onChanged} />}
        {pages > 0 && !reading && <figcaption className="mono">Page 1 of {pages}</figcaption>}
        {canKeepQr ? (
          <div className="sheet-acts">
            <RemoveButton id={paper.id} title={paper.title} />
            <QrKeepButton onKeep={onKeepQr!} />
          </div>
        ) : (
          <RemoveButton id={paper.id} title={paper.title} />
        )}
      </figure>
    </div>
  );
}
