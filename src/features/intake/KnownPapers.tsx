import { SHELVES, type Shelf } from '../../lib/ipc';
import './firstRun.css';

export interface KnownPaper {
  /** The name of the file that was dropped. */
  name: string;
  id: number | null;
  /** Where the same file is, relative to the folder, as the core reports it. */
  at: string;
}

/** Plain words for a path such as `Bills/2026/name.pdf` or `Inbox/name.pdf`. */
export function placeOf(at: string) {
  const parts = at.split('/');
  const file = parts.at(-1)!;
  const shelf = SHELVES.find((name) => name === parts[0]) ?? null;
  const year = shelf && parts.length === 3 ? parts[1] : null;
  const where = parts[0] === 'Inbox' ? 'waiting on your desk' : shelf ? `in ${shelf}${year ? `, ${year}` : ''}` : 'in your folder';
  return { file, shelf, where, waiting: parts[0] === 'Inbox' };
}

/** Where each waiting copy is now: still on the desk, filed since, or gone. */
export function papersNow(
  papers: KnownPaper[],
  files: readonly { id: number; path?: string }[],
  filed: readonly { file: { id: number }; shelf: Shelf; at?: string }[],
): KnownPaper[] {
  return papers.flatMap((paper) => {
    if (!placeOf(paper.at).waiting || paper.id === null) return [paper];
    const waiting = files.find((file) => file.id === paper.id);
    if (waiting) return [paper];
    const filing = filed.find((entry) => entry.file.id === paper.id);
    if (!filing) return [];
    // Filing usually gives the file a new name, so its whole new place is used.
    return [{ ...paper, at: filing.at ?? `${filing.shelf}/${paper.at.split('/').at(-1)!}` }];
  });
}

/** For each file already there: two copies of one sheet, and where the first one is. */
export function KnownPapers({ papers, onShow }: { papers: KnownPaper[]; onShow: (paper: KnownPaper) => void }) {
  if (!papers.length) return null;
  return (
    <ul className="known" aria-label="Already in your folder">
      {papers.slice(0, 3).map((paper) => {
        const { file, shelf, where } = placeOf(paper.at);
        return (
          <li key={`${paper.name}-${paper.at}`}>
            <span className={`twins ${shelf ? `p-${shelf.toLowerCase()}` : ''}`} aria-hidden="true">
              <i />
              <i />
              <b>=</b>
            </span>
            <span>
              {papers.length === 1 ? 'The one you have is ' : `${paper.name} is the same file as `}
              <span className="mono">{file}</span>, {where}.
            </span>
            {paper.id !== null && (
              <button type="button" className="tb" aria-label={`Show ${file}`} onClick={() => onShow(paper)}>
                Show it
              </button>
            )}
          </li>
        );
      })}
    </ul>
  );
}
