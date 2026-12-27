// The paper behind a line, brought out beside the receipt.
import { useEffect, useState } from 'react';
import { getFile, type FileView } from '../../lib/ipc';
import { formatDate } from '../desk/format';
import { PageCanvas } from '../desk/PageCanvas';
import { formatMoney, formatNumber } from '../money/money';
import type { BookPaper } from './core';
import { shopOf } from './ledger';
import { COVERED, plural } from './sheet';

export const amountOf = (p: BookPaper, covered: boolean) =>
  p.totalMinor === null ? 'no amount' : covered ? COVERED : p.currency ? formatMoney(BigInt(p.totalMinor), p.currency) : formatNumber(BigInt(p.totalMinor), null);

export const dayOf = (p: BookPaper) => (p.date ? formatDate(p.date) : 'No date');

/** The page itself. Covered, it is not drawn at all, since it shows the amount. */
export function Picture({ id, covered, width, height }: { id: number; covered: boolean; width: number; height: number }) {
  const [file, setFile] = useState<FileView | null>(null);
  useEffect(() => {
    let live = true;
    setFile(null);
    if (!covered) getFile(id).then((found) => live && setFile(found)).catch(() => {});
    return () => {
      live = false;
    };
  }, [id, covered]);
  return (
    <span className="behind-picture mp-picture" style={{ minHeight: height }}>
      {covered ? <span className="mp-veil" style={{ width: width * 0.72, height }}>Covered</span> : file && <PageCanvas file={file} maxPx={width * 3} width={width} height={height} />}
    </span>
  );
}

const MANY = 60;

export function Opened({ label, papers, covered, onLook, onClose }: { label: string; papers: BookPaper[]; covered: boolean; onLook: (id: number) => void; onClose: () => void }) {
  const one = papers.length === 1;
  return (
    <section className="behind" aria-label={one ? `The paper from ${label}` : `${papers.length} papers from ${label}`}>
      <div className="behind-head">
        <h2 className="side-title">{one ? 'The paper' : `${label}, ${plural(papers.length, 'paper')}`}</h2>
        <button type="button" className="tb" onClick={onClose}>Close <kbd>Esc</kbd></button>
      </div>
      <ul>
        {papers.slice(0, MANY).map((p) => (
          <li key={p.id}>
            <button type="button" className={`behind-paper${one ? ' large' : ''}`} onClick={() => onLook(p.id)}
              aria-label={`Look closer at ${shopOf(p)}, ${dayOf(p)}, ${covered ? 'amount covered' : amountOf(p, false)}`}>
              <Picture id={p.id} covered={covered} width={one ? 240 : 40} height={one ? 300 : 52} />
              <span className="behind-words">
                <b>{shopOf(p)}</b>
                <span>{dayOf(p)} · {p.drawer ?? 'No drawer'}</span>
                <span className="behind-amount">{amountOf(p, covered)}</span>
              </span>
            </button>
          </li>
        ))}
      </ul>
      {papers.length > MANY && <p className="mp-quiet">The first {MANY} are shown. The List view has all {papers.length.toLocaleString('en-US')}.</p>}
    </section>
  );
}
