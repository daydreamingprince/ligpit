import type { ReactNode } from 'react';
import type { Paper } from '../desk/paperModel';
import { Condition, troubleOf } from './Condition';

/** A page in the pile or the grid, with what is wrong laid on it. */
export function SmallPaper({ paper, children }: { paper: Paper; children: ReactNode }) {
  const trouble = troubleOf(paper.state);
  return (
    <span className="mini">
      {children}
      {trouble && <Condition trouble={trouble} ext={paper.file.ext} />}
    </span>
  );
}
