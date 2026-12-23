import { useEffect, useState } from 'react';
import { onFileDrop, vaultStatus, type VaultIssue } from '../../lib/ipc';
import { useLayer } from '../look/useLayer';
import { dismissedFor, notesFrom, remember, tagWords, words, type Note } from './notices';
import './recovery.css';

const SHOWN = 4;

function Papers({ note, onAll }: { note: Note; onAll: () => void }) {
  const [all, setAll] = useState(false);
  const papers = note.items.filter((item) => item.paper);
  if (!papers.length) return null;
  return (
    <>
      <ul className="fn-papers">
        {(all ? papers : papers.slice(0, SHOWN)).map(({ key, paper }) => (
          <li key={key}>
            <span className="mono">{paper!.name}</span> <small>{paper!.place}</small>
          </li>
        ))}
      </ul>
      {!all && papers.length > SHOWN && (
        <button type="button" className="fn-all" onClick={() => {
          onAll();
          setAll(true);
        }}>
          Show all {papers.length}
        </button>
      )}
    </>
  );
}

function Sheet({ notes, onDismiss, onClose }: { notes: Note[]; onDismiss: (notes: Note[]) => void; onClose: () => void }) {
  const layer = useLayer((event) => {
    if (event.key === 'Escape') {
      event.preventDefault();
      onClose();
    }
  });
  const dismiss = (list: Note[]) => {
    // The button goes with its note, so the sheet takes the keyboard back first.
    layer.ref.current?.focus();
    onDismiss(list);
  };
  return (
    <div className="fn-scrim" onMouseDown={(event) => event.target === event.currentTarget && onClose()}>
      <div className="fn-sheet" role="dialog" aria-modal="true" aria-labelledby="fn-title" {...layer}>
        <header>
          <h2 id="fn-title">About your folder</h2>
          <button type="button" className="tb" onClick={onClose}>
            Close <kbd>Esc</kbd>
          </button>
        </header>
        <div className="fn-list">
          {notes.map((note) => {
            const said = words(note);
            return (
              <section key={note.group} aria-labelledby={`fn-${note.group}`}>
                <h3 id={`fn-${note.group}`}>{said.title}</h3>
                <p>{said.happened}</p>
                <p className="fn-todo">{said.todo}</p>
                {/* The button goes once pressed, so the sheet takes the keyboard back. */}
                <Papers note={note} onAll={() => layer.ref.current?.focus()} />
                <button type="button" className="secondary" aria-describedby={`fn-${note.group}`} onClick={() => dismiss([note])}>
                  Dismiss
                </button>
              </section>
            );
          })}
        </div>
        <footer>
          <p>A dismissed note doesn’t come back for the same thing.</p>
          {notes.length > 1 && (
            <button type="button" className="tb" onClick={() => dismiss(notes)}>
              Dismiss all
            </button>
          )}
        </footer>
      </div>
    </div>
  );
}

/** One small tag above the drawers. It takes no room from the desk and nothing waits for it. */
export function FolderNotices({ vault }: { vault: string | null }) {
  const [found, setFound] = useState<{ vault: string; issues: VaultIssue[] } | null>(null);
  const [dismissed, setDismissed] = useState<Set<string>>(new Set());
  const [open, setOpen] = useState(false);

  useEffect(() => {
    if (!vault) return;
    let live = true;
    vaultStatus()
      .then((status) => {
        if (!live) return;
        setDismissed(dismissedFor(vault));
        setFound({ vault, issues: status.recovery ?? [] });
      })
      .catch(() => {});
    return () => {
      live = false;
    };
  }, [vault]);

  // What is said about a drop is on the desk, so this must not lie over it.
  useEffect(() => {
    if (!open) return;
    let live = true;
    let stop: (() => void) | undefined;
    onFileDrop((event) => {
      if (event.type === 'drop') setOpen(false);
    })
      .then((off) => (live ? (stop = off) : off()))
      .catch(() => {});
    return () => {
      live = false;
      stop?.();
    };
  }, [open]);

  const notes = found && found.vault === vault ? notesFrom(found.issues, dismissed) : [];
  if (!notes.length) return null;

  const dismiss = (list: Note[]) => {
    const keys = list.flatMap((note) => note.items.map((item) => item.key));
    remember(vault!, keys);
    setDismissed((before) => new Set([...before, ...keys]));
    if (list.length === notes.length) setOpen(false);
  };

  return (
    <>
      <button type="button" className="fn-tag" data-keep-focus aria-haspopup="dialog" onClick={() => setOpen(true)}>
        {tagWords(notes.length)}
      </button>
      {open && <Sheet notes={notes} onDismiss={dismiss} onClose={() => setOpen(false)} />}
    </>
  );
}
