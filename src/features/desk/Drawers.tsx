import type { Shelf } from '../../lib/ipc';
import { WoodGrain } from './WoodGrain';

export interface Drawer {
  shelf: Shelf;
  count: number;
  last: string | null;
}

interface Props {
  drawers: Drawer[];
  chosen: Shelf | null;
  /** The drawer being looked into: pulled out, and not where a waiting paper is headed. */
  opened?: Shelf | null;
  /** The drawers have just been made: they rise into place. */
  rise?: boolean;
  /** Opens a drawer. A click never chooses one. Until the view exists the drawers only show. */
  onOpen?: (shelf: Shelf) => void;
  /** The drawer whose filing mark is showing. */
  got?: Shelf | null;
}

const papers = (count: number) => (count === 1 ? '1 paper' : `${count} papers`);

export function Drawers({ drawers, chosen, opened, rise, onOpen, got }: Props) {
  return (
    <div className={`cabinet${rise ? ' rise' : ''}`} role="group" aria-label="Drawers">
      {drawers.map(({ shelf, count, last }, i) => {
        const goes = !opened && shelf === chosen;
        const label = `${shelf}, ${papers(count)}${last ? `. Last filed: ${last}` : ''}${goes ? '. This paper goes here' : shelf === opened ? '. Open now' : ''}`;
        const inside = (
          <>
            <span className="peek" aria-hidden="true">
              <i />
              <i />
            </span>
            <span className="front" aria-hidden="true">
              <WoodGrain seed={i + 1} />
              <span className="card">
                <span className="label">
                  <span>{shelf}</span>
                  <em>{count}</em>
                </span>
                <span className="last">{last}</span>
              </span>
              <span className="pull">
                <kbd>{i + 1}</kbd>
                <b />
                <span className="verb">{goes ? 'Goes here' : shelf === opened ? 'Open now' : onOpen ? 'Open' : ''}</span>
              </span>
            </span>
          </>
        );
        const className = `drawer p-${shelf.toLowerCase()}${goes || shelf === opened ? ' goes' : ''}${onOpen ? ' opens' : ''}${got === shelf ? ' got' : ''}`;
        return onOpen ? (
          <button key={shelf} type="button" className={className} data-shelf={shelf} data-keep-focus aria-label={`Open ${label}`} onClick={() => onOpen(shelf)}>
            {inside}
          </button>
        ) : (
          <div key={shelf} className={className} data-shelf={shelf}>
            <span className="sr">{label}</span>
            {inside}
          </div>
        );
      })}
    </div>
  );
}
