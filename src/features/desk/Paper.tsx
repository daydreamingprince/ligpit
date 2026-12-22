import { useEffect, useRef, useState } from 'react';
import type { FileView } from '../../lib/ipc';
import { loadPage, pageKey } from './pageImages';
import { PageCanvas } from './PageCanvas';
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
}

/**
 * Under a page that is still being read: what is happening, and a count of seconds that keeps
 * moving, because the first reading after installing can take more than a minute.
 */
function Reading({ queued }: { queued: boolean }) {
  const [seconds, setSeconds] = useState(0);
  useEffect(() => {
    const started = Date.now();
    const timer = setInterval(() => setSeconds(Math.floor((Date.now() - started) / 1000)), 1000);
    return () => clearInterval(timer);
  }, []);
  const time = seconds < 60 ? `${seconds} s` : `${Math.floor(seconds / 60)} min ${seconds % 60} s`;
  return (
    <figcaption className="reading-now">
      <b aria-hidden="true" />
      {queued ? 'Waiting for its turn' : 'Reading this page'}
      {seconds >= 3 && <span className="mono"> {time}</span>}
    </figcaption>
  );
}

export function Paper({ paper, next, pageCount, onLookCloser }: Props) {
  const stage = useRef<HTMLDivElement>(null);
  const { width, height } = useSize(stage, 500, 500);
  const pages = pageCount && pageCount > 1 ? pageCount : 0;

  useEffect(() => {
    if (next && next.ocrState !== 'unsupported') void loadPage(pageKey(next), next.id, DESK_PX);
  }, [next]);

  const reading = paper.state === 'reading';

  const picture = (
    <PageCanvas file={paper.file} maxPx={DESK_PX} width={Math.max(40, width - 28)} height={Math.max(40, height - 22 - (pages ? 26 : 0) - (reading ? 28 : 0))} first />
  );

  return (
    <div className="stage" ref={stage}>
      <figure className={`sheet-wrap${reading ? ' is-reading' : ''}`} key={paper.id}>
        {onLookCloser ? (
          <button type="button" className="sheet" data-keep-focus aria-label={`Look closer at ${paper.title}`} onClick={() => onLookCloser(paper.id)}>
            {picture}
            {reading && <span className="scan" aria-hidden="true" />}
          </button>
        ) : (
          <div className="sheet" role="img" aria-label={paper.title}>
            {picture}
            {reading && <span className="scan" aria-hidden="true" />}
          </div>
        )}
        {reading && <Reading queued={paper.file.ocrState === 'queued'} />}
        {pages > 0 && !reading && <figcaption className="mono">Page 1 of {pages}</figcaption>}
      </figure>
    </div>
  );
}
