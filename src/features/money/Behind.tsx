// The papers behind the chosen line, laid out beside the receipt.
import { useEffect, useState } from 'react';
import { getFile, type FileView, type MoneyPaper } from '../../lib/ipc';
import { PageCanvas } from '../desk/PageCanvas';
import { formatMoney, formatNumber } from './money';
import { dayOf, HIDDEN } from './Receipt';
import { shopOf, type Line } from './totals';

function Sheet({ paper, hidden, large, onLook }: { paper: MoneyPaper; hidden: boolean; large: boolean; onLook: (id: number) => void }) {
  const [file, setFile] = useState<FileView | null>(null);
  useEffect(() => {
    let live = true;
    getFile(paper.id).then((found) => live && setFile(found)).catch(() => {});
    return () => {
      live = false;
    };
  }, [paper.id]);
  const amount = hidden ? HIDDEN : paper.currency ? formatMoney(BigInt(paper.totalMinor), paper.currency) : formatNumber(BigInt(paper.totalMinor), null);
  return (
    <li>
      <button type="button" className={`behind-paper${large ? ' large' : ''}`} onClick={() => onLook(paper.id)}
        aria-label={`Look closer at ${shopOf(paper)}, ${dayOf(paper)}, ${hidden ? 'amount hidden' : amount}`}>
        <span className={`behind-picture${hidden ? ' hidden' : ''}`}>
          {file && <PageCanvas file={file} maxPx={large ? 720 : 240} width={large ? 250 : 46} height={large ? 300 : 60} />}
        </span>
        <span className="behind-words">
          <b>{shopOf(paper)}</b>
          <span>{dayOf(paper)}</span>
          <span className="behind-amount">{amount}</span>
        </span>
      </button>
    </li>
  );
}

export function Behind({ line, hidden, onLook, onClose }: { line: Line; hidden: boolean; onLook: (id: number) => void; onClose: () => void }) {
  const many = line.papers.length > 1;
  return (
    <section className="behind" aria-label={many ? `${line.papers.length} papers behind this line` : 'The paper behind this line'}>
      <div className="behind-head">
        <h2 className="side-title">{many ? `${line.papers.length} papers behind this line` : 'The paper'}</h2>
        <button type="button" className="tb" onClick={onClose}>Close <kbd>Esc</kbd></button>
      </div>
      <ul className={many ? 'many' : undefined}>
        {line.papers.map((paper) => (
          <Sheet key={paper.id} paper={paper} hidden={hidden} large={!many} onLook={onLook} />
        ))}
      </ul>
    </section>
  );
}
