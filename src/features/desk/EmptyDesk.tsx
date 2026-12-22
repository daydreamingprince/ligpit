import type { Filed } from './deskStore';
import { PageCanvas } from './PageCanvas';

export function EmptyDesk({ filed, onChoose }: { filed: Filed[]; onChoose: () => void }) {
  if (!filed.length) {
    return (
      <div className="clear">
        <h1>Your desk is ready.</h1>
        <p>Drop a receipt, bill or ID anywhere in this window.</p>
        <button type="button" className="secondary" onClick={onChoose}>
          Choose files
        </button>
      </div>
    );
  }
  const count = filed.length;
  return (
    <div className="clear">
      <div className="fan">
        {filed.slice(-5).map((paper, i) => (
          <figure key={paper.file.id} className={`t${(i % 4) + 1} p-${paper.shelf.toLowerCase()}`}>
            <PageCanvas file={paper.file} maxPx={360} width={150} height={150} />
            <figcaption>{paper.shelf}</figcaption>
          </figure>
        ))}
      </div>
      <h1>Your desk is clear.</h1>
      <p>
        {count === 1 ? '1 paper is exactly where you’d look for it.' : `${count} papers are exactly where you’d look for them.`}
      </p>
    </div>
  );
}
