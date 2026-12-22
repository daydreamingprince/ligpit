import { useEffect, useRef } from 'react';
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

export function Paper({ paper, next, pageCount, onLookCloser }: Props) {
  const stage = useRef<HTMLDivElement>(null);
  const { width, height } = useSize(stage, 500, 500);
  const pages = pageCount && pageCount > 1 ? pageCount : 0;

  useEffect(() => {
    if (next && next.ocrState !== 'unsupported') void loadPage(pageKey(next), next.id, DESK_PX);
  }, [next]);

  const picture = (
    <PageCanvas file={paper.file} maxPx={DESK_PX} width={Math.max(40, width - 28)} height={Math.max(40, height - 22 - (pages ? 26 : 0))} first />
  );

  return (
    <div className="stage" ref={stage}>
      <figure className="sheet-wrap" key={paper.id}>
        {onLookCloser ? (
          <button type="button" className="sheet" data-keep-focus aria-label={`Look closer at ${paper.title}`} onClick={() => onLookCloser(paper.id)}>
            {picture}
          </button>
        ) : (
          <div className="sheet" role="img" aria-label={paper.title}>
            {picture}
          </div>
        )}
        {pages > 0 && <figcaption className="mono">Page 1 of {pages}</figcaption>}
      </figure>
    </div>
  );
}
