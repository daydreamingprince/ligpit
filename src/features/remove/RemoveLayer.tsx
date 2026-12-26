import { useEffect, useRef, useState } from 'react';
import { errorCode, removalCheck, removeFile, restoreRemoved, type FileView, type RemovalCheck } from '../../lib/ipc';
import type { DeskStore } from '../desk/deskStore';
import { safeName } from '../desk/format';
import { useLayer } from '../look/useLayer';
import { onAskRemove } from './ask';
import { comeBack, takePicture } from './away';
import { BasketIcon } from './BasketIcon';
import { words } from './words';
import './remove.css';

interface Question extends RemovalCheck {
  id: number;
}

function Ask({ question, busy, onRemove, onKeep }: { question: Question; busy: boolean; onRemove: () => void; onKeep: () => void }) {
  const keep = useRef<HTMLButtonElement>(null);
  const layer = useLayer((event) => {
    // A held key never answers.
    if (event.repeat && (event.key === 'Enter' || event.key === ' ')) event.preventDefault();
    else if (event.key === 'Escape') {
      event.preventDefault();
      onKeep();
    }
  });
  const { canTrash, onlyCopy, otherCopies, reading, name } = question;
  // The safe answer has the keyboard, so Enter keeps the paper. It takes it again only if
  // the yes button goes and the keyboard would otherwise reach the desk behind.
  useEffect(() => {
    const active = document.activeElement;
    const lost = !(active instanceof HTMLElement) || active === document.body || active === document.documentElement
      || active === active.closest('.remove-card') || !active.isConnected || active.matches(':disabled');
    if (lost) keep.current?.focus();
  }, [canTrash]);
  return (
    <div className="scrim remove-scrim" onMouseDown={(event) => event.target === event.currentTarget && onKeep()}>
      <div
        className="remove-card"
        role="alertdialog"
        aria-modal="true"
        aria-busy={busy}
        aria-labelledby="remove-title"
        aria-describedby="remove-words"
        {...layer}
        onKeyDown={(event) => {
          // Search would open underneath the question, so it waits for an answer.
          if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 'k') {
            event.preventDefault();
            event.stopPropagation();
          } else layer.onKeyDown(event);
        }}
      >
        <h2 id="remove-title">{canTrash ? words.title : words.noBinTitle}</h2>
        <p className="mono remove-name">{safeName(name)}</p>
        <div id="remove-words">
          {!canTrash ? (
            <p>{words.noBin()}</p>
          ) : (
            <>
              <p className={onlyCopy ? 'remove-only' : undefined}>{onlyCopy ? words.onlyCopy() : words.copied()}</p>
              {otherCopies > 0 && <p>{words.twin}</p>}
              {reading && <p>{words.reading}</p>}
            </>
          )}
        </div>
        <p className="sr" role="status">{busy ? 'Removing…' : ''}</p>
        <div className="remove-acts">
          <button ref={keep} type="button" className="secondary" aria-disabled={busy} onClick={onKeep}>
            {canTrash ? words.keep : words.close}
          </button>
          {canTrash && (
            <button
              type="button"
              className="secondary remove-do"
              aria-disabled={busy}
              onClick={(event) => {
                // The second half of a double click answers nothing.
                if (!busy && event.detail < 2) onRemove();
              }}
            >
              <BasketIcon />
              {words.confirm()}
            </button>
          )}
        </div>
      </div>
    </div>
  );
}

/** The one question, its keys, and what happens after a yes. */
export function RemoveLayer({ store, onRemoved }: { store: DeskStore; onRemoved: (id: number) => void }) {
  const [question, setQuestion] = useState<Question | null>(null);
  const [busy, setBusy] = useState(false);
  const latest = useRef(0);

  useEffect(
    () =>
      onAskRemove((id) => {
        const turn = ++latest.current;
        removalCheck(id)
          .then((found) => {
            if (turn === latest.current) setQuestion({ ...found, id });
          })
          .catch((error: unknown) => {
            store.say(errorCode(error) === 'fileMissing' ? words.gone : words.failed);
            void store.reload();
          });
      }),
    [store],
  );

  // R or Delete asks about the paper being looked at, by pressing its own Remove button.
  // Neither is Enter, and neither removes anything.
  useEffect(() => {
    const keys = (event: KeyboardEvent) => {
      if (event.key.toLowerCase() !== 'r' && event.key !== 'Delete') return;
      if (event.repeat || event.metaKey || event.ctrlKey || event.altKey) return;
      const target = event.target as HTMLElement;
      if (target.isContentEditable || target.matches('input, textarea, select, [contenteditable]')) return;
      if (document.querySelector('.remove-card, .about, .news, .keys-card, .fn-sheet, [role="menu"]')) return;
      const preview = document.querySelector('.preview');
      // Search lies over the desk; only a large view opened from it has a paper to ask about.
      if (!preview && document.querySelector('.scrim .search')) return;
      const button = (preview ?? document).querySelector<HTMLButtonElement>('[data-remove]');
      if (!button) return;
      event.preventDefault();
      event.stopPropagation();
      button.click();
    };
    window.addEventListener('keydown', keys, true);
    return () => window.removeEventListener('keydown', keys, true);
  }, []);

  const putBack = async (id: number) => {
    try {
      const { file, restoredName } = await restoreRemoved(id);
      await store.broughtBack(file);
      comeBack(id);
      store.say(restoredName === 'changed' ? words.putBackRenamed(safeName(file.filename)) : words.putBack, file.shelf ?? undefined);
    } catch {
      store.say(words.notPutBack(), undefined, 20_000);
      void store.reload();
    }
  };

  const remove = ({ id, onlyCopy }: Question) => {
    setBusy(true);
    const picture = takePicture();
    void store.inTurn(async () => {
      let file: FileView;
      try {
        file = (await removeFile(id)).file;
      } catch (error) {
        picture?.drop();
        setBusy(false);
        const code = errorCode(error);
        if (code === 'noTrash') {
          store.announce(words.noBin());
          return setQuestion((now) => now && { ...now, canTrash: false });
        }
        setQuestion(null);
        store.say(code === 'fileMissing' || code === 'notFound' ? words.gone : words.failed, undefined, 12_000);
        return void store.reload();
      }
      setBusy(false);
      setQuestion(null);
      onRemoved(id);
      picture?.go(id);
      await store.takenOff(file, onlyCopy ? words.doneOnly() : words.doneCopy(), () => putBack(id));
    });
  };

  if (!question) return null;
  return <Ask question={question} busy={busy} onRemove={() => remove(question)} onKeep={() => !busy && setQuestion(null)} />;
}
