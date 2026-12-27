// What a paper in a drawer says about itself: the desk's sentence, with the same
// editable words and drawer chip, and the few things that can be done with it.
import { RemoveButton } from '../remove/RemoveButton';
import { useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent, type ReactNode } from 'react';
import {
  errorCode, moneyGet, moneySet, moneyUndo, moveFile, onOcrProgress, renameFile, showInFolder,
  type FileView, type MoneyPaperView, type MoneySetChanges, type Shelf,
} from '../../lib/ipc';
import type { DeskStore } from '../desk/deskStore';
import { formatDate, parseDate, safeName, titleFromFilename } from '../desk/format';
import { NOTES, PLACEHOLDER, split, type MessageKey } from '../desk/messages';
import type { Edits, PaperMoney } from '../desk/paperModel';
import { DrawerMenu, Editable } from '../desk/Sentence';
import { formatDecimal, parseTyped, placesOf, toDecimal, toMinor } from '../money/money';
import { AmountControls, MoneyButton } from '../money/MoneyMenu';
import { ReminderEditor } from '../reminders/ReminderEditor';
import { Icon } from '../shell/Icon';
import { isMac, shortcut } from '../shell/platform';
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
  const [moneyPaper, setMoneyPaper] = useState<MoneyPaperView | null | undefined>(undefined);
  const [addingAmount, setAddingAmount] = useState(false);
  const [said, setSaid] = useState<{ text: string; undo?: boolean } | null>(null);
  const [moneyProblem, setMoneyProblem] = useState<string | null>(null);
  const [badAmount, setBadAmount] = useState(false);
  const moneyRoot = useRef<HTMLDivElement>(null);
  const moneyLine = useRef<Promise<void>>(Promise.resolve());
  const moneyOrigin = useRef<'inline' | 'below' | null>(null);
  const pendingMoneyFocus = useRef<'choice' | 'undo' | 'add' | null>(null);
  const addAmountButton = useRef<HTMLButtonElement>(null);
  const filedScroll = useRef<HTMLDivElement>(null);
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

  const moneyErrorText = (error: unknown) => {
    const code = errorCode(error);
    const message = (error as { message?: string }).message;
    if (code === 'vaultMissing') void store.checkFolder();
    if (message && ['invalidAmount', 'moneyFailed', 'newerLigpit', 'fileChanged', 'notFiled'].includes(code)) return message;
    return refusal(code, 'saved', message);
  };

  useEffect(() => {
    let live = true;
    setMoneyPaper(undefined);
    setAddingAmount(false);
    setSaid(null);
    setBadAmount(false);
    setMoneyProblem(null);
    void moneyGet(file.id).then((view) => {
      if (live) setMoneyPaper(view);
    }, (error: unknown) => {
      if (!live) return;
      setMoneyPaper(null);
      setMoneyProblem(moneyErrorText(error));
    });
    return () => { live = false; };
    // The paper's content decides its money; moving or renaming it does not.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [file.id, file.sha256, store]);

  useEffect(() => {
    let live = true;
    let stop: (() => void) | undefined;
    onOcrProgress((progress) => {
      if (!progress.files.some((update) => update.relPath === file.path)) return;
      moneyLine.current = moneyLine.current.then(async () => {
        try {
          const view = await moneyGet(file.id);
          if (!live) return;
          setMoneyPaper(view);
          setMoneyProblem(null);
        } catch (error) {
          if (!live) return;
          setMoneyPaper(null);
          setMoneyProblem(moneyErrorText(error));
        }
      });
    })
      .then((unlisten) => {
        if (live) stop = unlisten;
        else unlisten();
      })
      .catch(() => {});
    return () => {
      live = false;
      stop?.();
    };
    // A finished reading can change the saved amount on the paper that is open.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [file.id, file.path, store]);

  useEffect(() => {
    if (addingAmount) moneyRoot.current?.querySelector<HTMLElement>('[role="textbox"][aria-label^="Amount"]')?.focus();
  }, [addingAmount]);

  // The keyboard stays with the money controls as they change, and on Undo goes back to the
  // control that came back.
  useLayoutEffect(() => {
    const pending = pendingMoneyFocus.current;
    if (!pending) return;
    const root = moneyRoot.current;
    if (pending === 'add') {
      pendingMoneyFocus.current = null;
      addAmountButton.current?.focus();
      return;
    }
    if (pending === 'choice') {
      pendingMoneyFocus.current = null;
      const target = moneyOrigin.current === 'inline'
        ? root?.querySelector<HTMLElement>('.cur-ask')
          ?? root?.querySelector<HTMLElement>('.cur-line .quiet-link')
        : root?.querySelector<HTMLElement>('.cur-line .quiet-link')
          ?? root?.querySelector<HTMLElement>('.cur-ask');
      target?.focus();
      return;
    }
    pendingMoneyFocus.current = null;
    const amountShown = !!moneyPaper?.money && moneyPaper.money.totalMinor !== null;
    const inlineFirst = moneyOrigin.current !== 'below';
    const control = inlineFirst
      ? root?.querySelector<HTMLElement>('.cur-ask') ?? root?.querySelector<HTMLElement>('.cur-line .quiet-link')
      : root?.querySelector<HTMLElement>('.cur-line .quiet-link') ?? root?.querySelector<HTMLElement>('.cur-ask');
    const target = !amountShown && canAddAmount ? addAmountButton.current : control;
    target?.focus();
  });

  const markMore = () => {
    const box = filedScroll.current;
    box?.toggleAttribute('data-more', box.scrollHeight - box.scrollTop - box.clientHeight > 1);
  };

  useLayoutEffect(() => {
    markMore();
    const box = filedScroll.current;
    if (!box || typeof ResizeObserver === 'undefined') return;
    const sizes = new ResizeObserver(markMore);
    sizes.observe(box);
    for (const child of box.children) sizes.observe(child);
    return () => sizes.disconnect();
  }, [moneyPaper, addingAmount, said, badAmount, moneyProblem, problem]);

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

  const money = moneyPaper?.money ?? null;
  const kind = moneyPaper?.docKind ?? null;
  const effectiveCurrency = money && !money.currencyIsGuess ? money.currency : null;
  const direction = money?.moneyDirection ?? 'out';
  const hasAmount = !!money && money.totalMinor !== null;
  const showAmount = hasAmount || addingAmount;
  let amountText = money?.totalMinor == null ? '' : toDecimal(BigInt(money.totalMinor), placesOf(effectiveCurrency));
  let dropped = false;
  if (amountText) {
    const places = placesOf(effectiveCurrency);
    const { minor, exact } = toMinor(amountText, places);
    dropped = !exact;
    if (exact) amountText = toDecimal(minor, places);
  }
  const shownAmount = formatDecimal(amountText, effectiveCurrency);
  const moneyModel: PaperMoney | null = money ? {
    amount: amountText,
    currency: effectiveCurrency,
    guess: effectiveCurrency ? null : money.currencyIsGuess ? money.currency : null,
    direction,
    doubtful: dropped || money.amountNeedsCheck,
  } : null;

  const submitMoney = (work: () => Promise<MoneyPaperView>, text: string) => {
    setMoneyProblem(null);
    moneyLine.current = moneyLine.current.then(async () => {
      try {
        const view = await work();
        setMoneyPaper(view);
        setBadAmount(false);
        setAddingAmount(false);
        setSaid({ text, undo: true });
        store.offerUndo(() => {
          const button = document.querySelector<HTMLButtonElement>('.money-said button');
          if (!button || button.disabled) return false;
          button.click();
          return true;
        });
      } catch (error) {
        pendingMoneyFocus.current = null;
        setSaid(null);
        setMoneyProblem(moneyErrorText(error));
        redraw((n) => n + 1);
      }
    });
    return moneyLine.current;
  };

  const undoMoney = () => {
    setMoneyProblem(null);
    moneyLine.current = moneyLine.current.then(async () => {
      try {
        const view = await moneyUndo(file.id);
        pendingMoneyFocus.current = 'undo';
        setMoneyPaper(view);
        setBadAmount(false);
        setAddingAmount(false);
        setSaid({ text: 'Put back.' });
        redraw((n) => n + 1);
      } catch (error) {
        pendingMoneyFocus.current = null;
        setSaid(null);
        setMoneyProblem(moneyErrorText(error));
        redraw((n) => n + 1);
      }
    });
  };

  const changeAmount = (typed: string) => {
    redraw((n) => n + 1);
    if (typed === shownAmount) {
      if (addingAmount && !hasAmount) setAddingAmount(false);
      return;
    }
    if (!typed) {
      setBadAmount(false);
      if (!hasAmount) {
        setAddingAmount(false);
        return;
      }
      void submitMoney(() => moneySet(file.id, { totalMinor: '' }), 'Amount removed.');
      return;
    }
    const parsed = parseTyped(typed, moneyModel?.currency ?? null);
    if (!parsed) {
      setBadAmount(true);
      setMoneyProblem(null);
      return;
    }
    if (!parsed.currency && hasAmount && parsed.decimal === amountText) {
      setBadAmount(false);
      return;
    }
    const code = parsed.currency ?? moneyModel?.currency ?? null;
    const { minor } = toMinor(parsed.decimal, placesOf(code));
    const changes: MoneySetChanges = { totalMinor: minor.toString() };
    if (parsed.currency) changes.currency = parsed.currency;
    setBadAmount(false);
    void submitMoney(() => moneySet(file.id, changes), 'Amount saved.');
  };

  const onMoneyEdit = (patch: Edits) => {
    if (patch.currency) {
      const code = patch.currency;
      pendingMoneyFocus.current = 'choice';
      void submitMoney(() => moneySet(file.id, { currency: code }), 'Currency saved.');
    }
    if (patch.direction && patch.direction !== direction) {
      const nextDirection = patch.direction;
      pendingMoneyFocus.current = 'choice';
      void submitMoney(() => moneySet(file.id, { moneyDirection: nextDirection }), 'Direction saved.');
    }
  };

  const moneyNote = badAmount ? NOTES.badAmount
    : moneyModel && hasAmount && moneyModel.direction !== 'notPayment' && !moneyModel.currency ? NOTES.currencyUnknownFiled
    : moneyModel && hasAmount && moneyModel.doubtful ? NOTES.amountDoubt
    : null;

  const amountWord = (
    <Editable
      field="amount"
      value={shownAmount}
      placeholder={PLACEHOLDER.amount}
      doubtful={!!moneyModel?.doubtful}
      onInput={() => {}}
      onCommit={changeAmount}
      onCancel={() => {
        setBadAmount(false);
        setMoneyProblem(null);
        if (addingAmount && !hasAmount) {
          pendingMoneyFocus.current = 'add';
          setAddingAmount(false);
        }
        redraw((n) => n + 1);
      }}
      onDone={onDone}
    />
  );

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
      } else if (part.slot === 'amount') {
        out.push(
          <span className="slot" key="amount">
            {amountWord}
            {moneyModel && hasAmount && !moneyModel.currency && (
              <>{' '}<MoneyButton money={moneyModel} inline onEdit={onMoneyEdit} onStart={(where) => { moneyOrigin.current = where; }} /></>
            )}
          </span>,
        );
      } else out.push(word(part.slot as 'name' | 'date'));
    }
    return out;
  };

  // The drawer and the reminders are read again, and Cmd/Ctrl+Z takes this change back first.
  const reminded = () => {
    store.offerUndo(() => {
      const button = document.querySelector<HTMLButtonElement>('.reminder .reminder-said button');
      button?.click();
      return !!button;
    });
    store.reread(file.id);
  };

  const canAddAmount = kind === 'receipt' || kind === 'bill' || kind === 'warranty';
  const moneyKeys = (event: KeyboardEvent) => {
    const typing = (event.target as HTMLElement).getAttribute('role') === 'textbox';
    if (typing || !(event.metaKey || event.ctrlKey) || event.key.toLowerCase() !== 'z' || !said?.undo) return;
    event.preventDefault();
    event.stopPropagation();
    undoMoney();
  };

  const mainKey: MessageKey = showAmount && direction === 'out' ? 'filed.paid' : 'filed';
  const extraKey: MessageKey | null = showAmount
    ? direction === 'in' ? 'amount.in' : direction === 'notPayment' ? 'amount.none' : null
    : null;

  // A held key never chooses, moves or opens twice.
  const once = (event: KeyboardEvent) => {
    if (event.repeat && (event.key === 'Enter' || event.key === ' ' || /^[1-6]$/.test(event.key))) {
      event.preventDefault();
      event.stopPropagation();
    }
  };

  return (
    <div className="filed" onKeyDownCapture={once}>
      <div ref={filedScroll} className="filed-scroll" onScroll={markMore}>
        <div ref={moneyRoot} onKeyDown={moneyKeys}>
          <p className="sentence">
            {sentence(mainKey)}
            {extraKey && <>{' '}<span>{sentence(extraKey)}</span></>}
          </p>
          {showAmount && moneyNote && (
            <p className="note" role={badAmount ? 'alert' : undefined}>
              <Icon name="info" />
              <span>{moneyNote}</span>
            </p>
          )}
          {showAmount && moneyModel && <AmountControls money={moneyModel} onEdit={onMoneyEdit} onStart={(where) => { moneyOrigin.current = where; }} />}
          {!showAmount && canAddAmount && moneyPaper !== undefined && moneyPaper !== null && (
            <p className="cur-line">
              <button
                ref={addAmountButton}
                type="button"
                className="filed-link"
                onClick={() => {
                  setBadAmount(false);
                  setMoneyProblem(null);
                  setAddingAmount(true);
                }}
              >
                Add the amount
              </button>
            </p>
          )}
          {said && (
            <p className="reminder-said money-said" role="status">
              {said.text}
              {said.undo && (
                <button type="button" className="filed-link" onClick={undoMoney}>
                  Undo <kbd>{shortcut('Z')}</kbd>
                </button>
              )}
            </p>
          )}
        </div>
        <ReminderEditor file={file} onChanged={reminded} onDone={onDone} />
        <p className="mono fine filed-path">{safeName(file.path)}</p>
        <p className="filed-no" role="alert">{problem || moneyProblem}</p>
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
