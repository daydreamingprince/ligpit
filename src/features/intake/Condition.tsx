import { useState } from 'react';
import { readAgain, showInFolder, type FileView } from '../../lib/ipc';
import type { PaperState } from '../desk/paperModel';
import { Icon } from '../shell/Icon';
import { isMac } from '../shell/platform';
import './firstRun.css';

export type Trouble = 'locked' | 'unreadable' | 'noText' | 'unsupported';

export const troubleOf = (state: PaperState): Trouble | null =>
  state === 'locked' || state === 'unreadable' || state === 'noText' || state === 'unsupported' ? state : null;

/** What is wrong, laid on the paper itself. Only a picture: the sentence beside it says it. */
export function Condition({ trouble, ext }: { trouble: Trouble; ext: string }) {
  return (
    <span className={`cond cond-${trouble}`} aria-hidden="true">
      {trouble === 'unreadable' && (
        <svg className="tear" viewBox="0 0 100 20" preserveAspectRatio="none">
          <path d="M-2 4 9 8 17 3 28 10 37 7 46 12 58 6 67 11 79 8 88 13 102 9V15L88 19 79 14 67 17 58 12 46 18 37 13 28 16 17 9 9 14-2 10Z" />
        </svg>
      )}
      <span className="slip-on">
        {trouble === 'locked' && <Icon name="lock" />}
        {trouble === 'locked' ? 'Password needed'
          : trouble === 'unreadable' ? 'Couldn’t read'
          : trouble === 'noText' ? 'No words found'
          : `.${ext.toLowerCase()} file`}
      </span>
    </span>
  );
}

/** The one next step the app has for this paper. */
export function TroubleStep({ trouble, id, onChanged }: { trouble: Trouble; id: number; ext?: string; onChanged?: (file: FileView) => void }) {
  const [failed, setFailed] = useState(false);
  const again = trouble === 'unreadable' || trouble === 'noText';
  if (again && !onChanged) return null;
  const go = (button: HTMLElement) => {
    setFailed(false);
    const done = again
      ? readAgain(id).then((file) => {
          // This button goes away with the trouble: a keyboard that was on it goes to the desk.
          if (document.activeElement === button) button.closest<HTMLElement>('.win')?.focus();
          onChanged!(file);
        })
      : showInFolder(id);
    done.catch(() => setFailed(true));
  };
  return (
    <p className="step">
      <button type="button" className="secondary" data-keep-focus onClick={(event) => go(event.currentTarget)}>
        {again ? 'Read it again' : `Show in ${isMac() ? 'Finder' : 'Explorer'}`}
      </button>
      {failed && <span role="alert">{again
        ? 'Couldn’t start reading it again. Your file is unchanged. Try again in a moment.'
        : 'Couldn’t show this file. It’s unchanged. Look for it in your folder.'}</span>}
    </p>
  );
}
