import { pickFolder } from '../../lib/ipc';
import { MiniDrawers } from '../intake/MiniDrawers';
import { PathText } from './PathText';
import './setup.css';

interface Props {
  /** Missing folder, or a folder, settings or index that cannot be used. */
  missing: boolean;
  path: string | null;
  message: string | null;
  onRetry: () => void;
  onChoose: (path: string) => void;
}

export function FolderProblem({ missing, path, message, onRetry, onChoose }: Props) {
  const choose = async () => {
    const chosen = await pickFolder().catch(() => null);
    if (chosen) onChoose(chosen);
  };
  // The first sentence says what happened; the rest, such as that the files are safe, reads below it.
  const [, happened = message, rest] = message?.match(/^(.+?\.)\s+(.+)$/) ?? [];
  return (
    <div className="first">
      <section className="sheet-card" aria-labelledby="problem-title">
        <MiniDrawers gap={missing} />
        <h1 id="problem-title">{missing ? 'Ligpit can’t find your folder.' : happened}</h1>
        {missing ? (
          <p className="first-private">Your papers are ordinary files in that folder, so they go wherever the folder goes.</p>
        ) : (
          rest && <p className="first-private">{rest}</p>
        )}
        {path && <p className="pathbox mono"><PathText path={path} /></p>}
        <p>
          {missing
            ? 'It may have been moved or renamed. If it is on a drive, plug the drive in. Then try again, or choose the folder where it is now.'
            : 'Try again, or choose your folder again.'}
        </p>
        <div className="card-acts">
          {path && (
            <button type="button" className="primary large" onClick={onRetry} autoFocus>
              Try again
            </button>
          )}
          <button type="button" className={path ? 'secondary' : 'primary large'} onClick={choose} autoFocus={!path}>
            Choose folder
          </button>
        </div>
      </section>
    </div>
  );
}
