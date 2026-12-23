import { useEffect, useRef, useState } from 'react';
import {
  defaultVaultPath, errorCode, pickFolder, vaultChoose, vaultInspect, type SyncKind, type VaultInspect,
} from '../../lib/ipc';
import { AboutIcon } from '../about/AboutIcon';
import { MiniDrawers } from '../intake/MiniDrawers';
import { SyncNote } from './SyncNote';

interface Props {
  settingsUnreadable?: boolean;
  onDone: (vault: string, syncKind: SyncKind | null) => void;
}

const WRITE_FAILED = 'Ligpit can’t save to this folder. Choose another one.';

export function FirstRun({ settingsUnreadable, onDone }: Props) {
  const [path, setPath] = useState('');
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  // The answer is kept with its path, so one about a folder no longer chosen is never shown.
  const [answer, setAnswer] = useState<{ path: string; folder: VaultInspect | null } | null>(null);
  const [slow, setSlow] = useState(false);
  const primary = useRef<HTMLButtonElement>(null);
  const another = useRef<HTMLButtonElement>(null);
  const looked = !!path && answer?.path === path;
  const folder = looked ? answer!.folder : null;
  const blocked = folder?.writable === false || problem === WRITE_FAILED;
  const inUse = !!folder && (folder.isVault || folder.hasFiles);

  useEffect(() => {
    if (!path) return;
    let live = true;
    const timer = setTimeout(() => setSlow(true), 400);
    vaultInspect(path)
      // If it cannot be looked at, Continue still works and says what is wrong.
      .catch(() => null)
      .then((found) => {
        clearTimeout(timer);
        if (!live) return;
        setSlow(false);
        setAnswer({ path, folder: found });
      });
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [path]);

  useEffect(() => {
    defaultVaultPath()
      .then((found) => setPath((current) => current || found))
      .catch(() => setProblem('Ligpit couldn’t find your Documents folder. Choose a folder.'));
  }, []);

  // A button that cannot be pressed cannot hold focus, so it goes to the way out.
  useEffect(() => {
    (blocked ? another : primary).current?.focus();
  }, [path, looked, blocked]);

  const choose = async () => {
    const chosen = await pickFolder().catch(() => null);
    if (!chosen) return;
    setPath(chosen);
    setProblem(null);
  };

  const create = async () => {
    if (!looked || busy || blocked) return;
    setBusy(true);
    setProblem(null);
    try {
      const choice = await vaultChoose(path);
      onDone(choice.vault, choice.syncKind);
    } catch (error) {
      const code = errorCode(error);
      setProblem(
        code === 'indexFailed' ? 'Ligpit couldn’t make its list of the papers in this folder. Your files are unchanged. Try again.'
        : code === 'settingsWriteFailed' ? 'Ligpit couldn’t save your choice. Check free space and try again.'
        : WRITE_FAILED,
      );
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="first">
      <section className="sheet-card" aria-labelledby="first-title">
        <header className="card-head">
          <AboutIcon />
          <div>
            <h1 id="first-title">Where should Ligpit keep your files?</h1>
            <p className="fine">For receipts, bills, warranties, IDs and other papers.</p>
          </div>
        </header>
        {settingsUnreadable && (
          <p>Ligpit couldn’t read its settings. Choose your folder again. The files in it are not touched.</p>
        )}
        <p>
          {folder?.isVault
            ? 'This is already a Ligpit folder. Ligpit will open it as it is, and your files stay where they are.'
            : folder?.hasFiles
              ? 'This folder already has files. Ligpit will leave them where they are, add any missing folders, and make them searchable.'
              : 'Ligpit makes a plain folder here. Your files stay yours, and you can open them without Ligpit.'}
        </p>
        <p className="pathbox mono">{path || '…'}</p>
        <button ref={another} type="button" className="secondary" onClick={choose} disabled={busy}>
          Choose another folder
        </button>
        {!folder?.isVault && !blocked && <MiniDrawers />}
        {!folder?.isVault && (
          <p className="fine">Ligpit will add Inbox and six folders: Receipts, Warranties, Bills, IDs, Medical, Important.</p>
        )}
        {folder?.syncKind && !blocked && <SyncNote kind={folder.syncKind} />}
        {slow && !looked && <p className="fine">Looking at this folder…</p>}
        {(blocked || problem) && (
          <p className="boxed" role="alert">
            {blocked ? WRITE_FAILED : problem}
          </p>
        )}
        {blocked && folder && !folder.exists && (
          <p className="fine">If it is on a drive, check that the drive is plugged in.</p>
        )}
        <button
          ref={primary}
          type="button"
          className="primary large"
          onClick={create}
          disabled={busy || blocked || !looked}
        >
          {busy ? 'Setting up…' : inUse && !blocked ? 'Use this folder' : 'Continue'}
        </button>
      </section>
    </div>
  );
}
