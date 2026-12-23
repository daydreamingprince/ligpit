import { RubberStamp } from '../intake/RubberStamp';
import type { Filed } from './deskStore';
import { PageCanvas } from './PageCanvas';

/** Three blank papers, to show what belongs here. Only a picture. */
function Waiting() {
  return (
    <div className="blanks still-life" aria-hidden="true">
      <span className="blank slim t1">
        <i /><i /><i /><i /><i /><i />
      </span>
      <span className="blank tall t2">
        <i /><i /><i /><i /><i />
        <span className="stamp p-warranties">Filed</span>
      </span>
      <span className="blank card t4">
        <i /><i /><i />
      </span>
      <RubberStamp className="rests" />
    </div>
  );
}

export function EmptyDesk({ filed, onChoose }: { filed: Filed[]; onChoose: () => void }) {
  if (!filed.length) {
    return (
      <div className="clear">
        <Waiting />
        <h1>Your desk is ready.</h1>
        <p>Drop a receipt, bill or ID anywhere in this window.</p>
        <p className="how">Ligpit reads it and says what it thinks it is. You check, then press Enter to file it.</p>
        <button type="button" className="secondary" onClick={onChoose}>
          Choose files
        </button>
      </div>
    );
  }
  const count = filed.length;
  return (
    <div className="clear">
      <div className="fan still-life">
        {filed.slice(-5).map((paper, i) => (
          <figure key={paper.file.id} className={`t${(i % 4) + 1} p-${paper.shelf.toLowerCase()}`}>
            <PageCanvas file={paper.file} maxPx={360} width={150} height={150} />
            <figcaption>{paper.shelf}</figcaption>
          </figure>
        ))}
        <RubberStamp className="rests" />
      </div>
      <h1>Your desk is clear.</h1>
      <p>
        {count === 1 ? '1 paper is exactly where you’d look for it.' : `${count} papers are exactly where you’d look for them.`}
      </p>
    </div>
  );
}
