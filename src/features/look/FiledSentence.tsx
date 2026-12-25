// What a paper in a drawer says about itself: the desk's sentence, with the same
// editable words and drawer chip, and the few things that can be done with it.
import { RemoveButton } from '../remove/RemoveButton';
import { useEffect, useRef, useState, type KeyboardEvent, type ReactNode } from 'react';
import { errorCode, moveFile, renameFile, showInFolder, type FileView, type Shelf } from '../../lib/ipc';
import type { DeskStore } from '../desk/deskStore';
import { formatDate, parseDate, safeName, titleFromFilename } from '../desk/format';
import { NOTES, split, type MessageKey } from '../desk/messages';
import { DrawerMenu, Editable } from '../desk/Sentence';
import { ReminderEditor } from '../reminders/ReminderEditor';
import { isMac } from '../shell/platform';
import { movedButNotChecked, refusal, type Deed } from './refusals';

const DATED = /^\d{4}-\d{2}-\d{2}_/;

/** The name as the sentence shows it. A name someone typed, with spaces, is shown as typed. */
export function nameOf(filename: string) {
  const shown = safeName(filename);
  const stem = shown.replace(/\.[A-Za-z0-9]{1,8}$/, '').replace(DATED, '');
  return stem.includes(' ') ? stem : titleFromFilename(shown);
}

interface Props {
  file: FileView;
  store: DeskStore;
  onLook: (id: number, withText?: boolean) => void;
  /** The paper is going to another drawer: shows it leaving, then resolves. */
  onLeave: (id: number, to: Shelf) => Promise<void>;
  /** Gives the keyboard back to the paper's row in the list. */
  onDone: () => void;
}

export function FiledSentence({ file, store, onLook, onLeave, onDone }: Props) {
  const [menu, setMenu] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  // What was typed stays on the page until the engine has answered.
  const [draft, setDraft] = useState<{ name?: string; date?: string }>({});
  const [, redraw] = useState(0);
  const shelf = file.shelf!;
  const name = nameOf(file.filename);
  const date = file.date ? formatDate(file.date) : '';
  // A second change can be typed before the first is saved, so each reads the paper when its turn comes.
  const shown = useRef(file);
  shown.current = file;
  useEffect(() => store.onList(file), [file, store]);
  const now = () => store.latest(shown.current);
  const waiting = useRef(0);

  const run = (deed: Deed, work: () => Promise<unknown>) => {
    setProblem(null);
    waiting.current += 1;
    const losses = store.losses(file.id);
    return store.inTurn(async () => {
      try {
        // A change typed before the paper was lost track of would carry it back.
        if (deed !== 'shown' && store.losses(file.id) !== losses) return;
        await work();
      } catch (error) {
        const code = errorCode(error);
        const message = (error as { message?: string }).message;
        setProblem(refusal(code, deed, message));
        if (code === 'vaultMissing') void store.checkFolder();
        // The file did move; only Ligpit's own notes are behind.
        if (code === 'indexFailed' || movedButNotChecked(code, message)) {
          await store.lost(file.id, now().shelf!);
        }
      } finally {
        waiting.current -= 1;
        if (!waiting.current) setDraft({});
      }
    });
  };

  const move = (to: Shelf) => {
    setMenu(false);
    onDone();
    if (to === shelf) return;
    void run('moved', async () => {
      const result = await moveFile(file.id, to);
      if (result.from === result.file.path) return;
      await onLeave(file.id, to);
      await store.moved(result.file);
      store.changed(file.id, `Moved to ${to}.`, to, 'Moved back.');
    });
  };

  const rename = (typed: string) => {
    redraw((n) => n + 1);
    if (!typed) return setProblem(refusal('invalidName', 'renamed'));
    if (typed === name && draft.name === undefined) return setProblem(null);
    setDraft((old) => ({ ...old, name: typed }));
    void run('renamed', async () => {
      // The date at the front of the filename stays, so the folder still sorts by date.
      const prefix = DATED.test(typed) ? '' : DATED.exec(now().filename)?.[0] ?? '';
      const result = await renameFile(file.id, prefix + typed);
      if (result.from === result.file.path) return;
      await store.moved(result.file);
      store.changed(file.id, 'Renamed.', result.file.shelf!, 'Name put back.');
    });
  };

  const redate = (typed: string) => {
    redraw((n) => n + 1);
    const iso = parseDate(typed);
    if (!typed || (iso === file.date && draft.date === undefined)) return setProblem(null);
    if (!iso) return setProblem(`${NOTES.badDate} Your file is unchanged.`);
    setDraft((old) => ({ ...old, date: formatDate(iso) }));
    void run('moved', async () => {
      const paper = now();
      if (paper.date === iso) return;
      const result = await moveFile(file.id, paper.shelf!, iso);
      await store.moved(result.file);
      store.changed(file.id, 'Date changed.', result.file.shelf!, 'Date put back.');
    });
  };

  const word = (slot: 'name' | 'date') => (
    <Editable
      key={slot}
      field={slot}
      value={draft[slot] ?? (slot === 'name' ? name : date)}
      placeholder={slot === 'name' ? 'give it a name' : 'add a date'}
      doubtful={false}
      onInput={() => {}}
      onCommit={slot === 'name' ? rename : redate}
      onCancel={() => {
        setProblem(null);
        redraw((n) => n + 1);
      }}
      onDone={onDone}
    />
  );

  const chip = (
    <button
      type="button"
      className={`chip p-${shelf.toLowerCase()} on`}
      aria-haspopup="menu"
      aria-expanded={menu}
      aria-label={`Drawer: ${shelf}. Move`}
      onClick={() => setMenu(!menu)}
    >
      {shelf}
    </button>
  );

  const sentence = (key: MessageKey) => {
    const parts = split(key);
    const out: ReactNode[] = [];
    for (let i = 0; i < parts.length; i += 1) {
      const part = parts[i]!;
      if (part.text !== undefined) out.push(part.text);
      else if (part.slot === 'shelf') {
        // The punctuation stays on the chip's line.
        const rest = parts[i + 1]?.text ?? '';
        const mark = /^[,.。、]/.exec(rest)?.[0] ?? '';
        out.push(<span className="nw" key="shelf">{chip}{mark}</span>);
        if (rest) out.push(rest.slice(mark.length));
        i += 1;
      } else out.push(word(part.slot as 'name' | 'date'));
    }
    return out;
  };

  // The drawer and the reminders are read again, and Cmd/Ctrl+Z takes this change back first.
  const reminded = () => {
    store.offerUndo(() => {
      const button = document.querySelector<HTMLButtonElement>('.reminder-said button');
      button?.click();
      return !!button;
    });
    store.reread(file.id);
  };

  // A held key never chooses, moves or opens twice.
  const once = (event: KeyboardEvent) => {
    if (event.repeat && (event.key === 'Enter' || event.key === ' ' || /^[1-6]$/.test(event.key))) {
      event.preventDefault();
      event.stopPropagation();
    }
  };

  return (
    <div className="filed" onKeyDownCapture={once}>
      <div className="filed-scroll">
        <p className="sentence">
          {sentence('filed')}
        </p>
        <ReminderEditor file={file} onChanged={reminded} onDone={onDone} />
        <p className="mono fine filed-path">{safeName(file.path)}</p>
        <p className="filed-no" role="alert">{problem}</p>
        <div className="filed-acts">
          <button type="button" className="secondary" onClick={() => onLook(file.id)}>Look closer</button>
          <span className="filed-more">
            <button type="button" className="filed-link" onClick={() => onLook(file.id, true)}>Show the text</button>
            <button
              type="button"
              className="filed-link"
              onClick={() => void run('shown', () => showInFolder(file.id))}
            >
              {isMac() ? 'Show in Finder' : 'Show in Explorer'}
            </button>
          </span>
        </div>
        <RemoveButton id={file.id} title={name} />
      </div>
      {menu && <DrawerMenu chosen={shelf} onShelf={move} onClose={() => setMenu(false)} />}
    </div>
  );
}
