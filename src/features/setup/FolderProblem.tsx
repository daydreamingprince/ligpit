import { pickFolder } from '../../lib/ipc';
import { MiniDrawers } from '../intake/MiniDrawers';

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
  return (
    <div className="first">
      <section className="sheet-card" aria-labelledby="problem-title">
        {missing && <MiniDrawers gap />}
        <h1 id="problem-title">{missing ? 'Ligpit can’t find your folder.' : message}</h1>
        {path && <p className="pathbox mono">{path}</p>}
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
          <button type="button" className="secondary" onClick={choose}>
            Choose folder
          </button>
        </div>
      </section>
    </div>
  );
}
