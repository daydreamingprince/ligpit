// The new file, stamped and put in its drawer, with the stamp and drawer of filing. Only a
// picture: the words under it say what was saved. Without motion it shows the end state.
import { WoodGrain } from '../desk/WoodGrain';
import { RubberStamp } from '../intake/RubberStamp';
import type { PdfCore, PdfPage } from './core';
import { PageImage } from './PageImage';

export function Filed({ core, page, shelf, drawer }: { core: PdfCore; page: PdfPage; shelf: string; drawer: boolean }) {
  return (
    <div className={`pdf-filed p-${shelf.toLowerCase()}`} aria-hidden="true">
      <div className="pdf-filed-paper">
        <PageImage core={core} page={page} />
        <span className="stamp">{drawer ? shelf : 'Saved'}{drawer && <small>saved</small>}</span>
      </div>
      <RubberStamp className="pdf-press" />
      {drawer && <div className="pdf-drawer">
        <span className="front">
          <WoodGrain seed={3} />
          <span className="pdf-label">{shelf}</span>
          <span className="pull"><b /></span>
        </span>
      </div>}
    </div>
  );
}
