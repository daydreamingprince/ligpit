import { useCallback, Fragment, useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react';
import { onOcrProgress, qrOpenLink, undoFiling } from '../../lib/ipc';
import { qrErrorMessage } from './errors';
import { Icon } from '../shell/Icon';
import type { Slip as Message } from '../desk/deskStore';
import { PlaceHead } from '../shell/PlaceHead';
import { focusIsLost } from '../shell/focus';
import { Slip } from '../shell/Slip';
import { Chooser } from './Chooser';
import { CodePicture } from './CodePicture';
import { clearDrop, pendingDrop, subscribeDrop } from './drop';
import { DropSorted } from './DropSorted';
import { EditLabels } from './EditLabels';
import { FULL_PX, FullCode } from './FullCode';
import { addressParts, withoutSecrets, alike, codeName, find, fullName, holdsSignIn, KIND_NAME, KINDS, markWords, plainDetails, rowTitle, sentence, shortTail } from './model';
import { createQrStore, useQr, type QrStore } from './qrStore';
import type { QrFound, QrRecord } from './types';
import './qr.css';

interface Props {
  onClose: () => void;
  onAddFiles: () => void;
  /** A found code picture opened from search, chosen when the list arrives. */
  initialSha?: string | null;
}

type Answer =
  | { kind: 'labels'; id: number; sha256: string }
  | { kind: 'not-code'; id: number; sha256: string };

const sub = (record: QrRecord) =>
  [record.person_label ? record.app_label ?? KIND_NAME[record.kind] : KIND_NAME[record.kind], shortTail(record)].filter(Boolean).join(' · ');

export function QrView({ onClose, onAddFiles, initialSha }: Props) {
  const store = useMemo(createQrStore, []);
  const state = useQr(store);
  const [query, setQuery] = useState('');
  const [chosenId, setChosen] = useState<string | null>(null);
  /** Which code on a paper that holds several. */
  const [at, setAt] = useState(0);
  const [full, setFull] = useState<string | null>(null);
  const [choice, setChoice] = useState<QrRecord[] | null>(null);
  /** The code whose name and kind are being typed. */
  const [editingId, setEditing] = useState<string | null>(null);
  const [moving, setMoving] = useState(false);
  const root = useRef<HTMLDivElement>(null);
  const field = useRef<HTMLInputElement>(null);
  const opener = useRef<HTMLElement | null>(null);
  const editOrigin = useRef<HTMLElement | null>(null);
  const editFromChange = useRef(false);
  const dropOrigin = useRef<HTMLElement | null>(null);
  const initialApplied = useRef(false);

  const queryNow = useRef(query);
  queryNow.current = query;
  const found = find(state.records, query);
  const chosen = found.find((r) => r.sha256 === chosenId) ?? (query ? found[0] : KINDS.flatMap((k) => found.filter((r) => r.kind === k))[0]) ?? null;

  const chosenNow = useRef<string | null>(chosen?.sha256 ?? null);
  chosenNow.current = chosen?.sha256;

  // A delayed focus never takes the keyboard from Search, Preview, About or
  // anything else the person opened over the QR screen.
  const focusFree = useCallback(() => {
    const here = root.current;
    if (!here) return false;
    const external = [...document.querySelectorAll<HTMLElement>('[role="dialog"], [role="menu"], .about, .news, .keys-card')]
      .some((layer) => !here.contains(layer));
    if (external) return false;
    const active = document.activeElement;
    if (!active || active === document.body || active === document.documentElement || active === here) return true;
    if (active instanceof HTMLElement && active.matches('.win')) return true;
    return here.contains(active);
  }, []);

  const captureFocus = useCallback((element: Element | null | undefined): HTMLElement | null => {
    if (!(element instanceof HTMLElement) || !element.isConnected) return null;
    if (element === document.body || element === document.documentElement) return null;
    return element;
  }, []);
  const usableFocus = useCallback((element: Element | null | undefined): HTMLElement | null => {
    const captured = captureFocus(element);
    if (!captured) return null;
    if (captured.matches(':disabled') || captured.closest('[inert]')) return null;
    return captured;
  }, [captureFocus]);
  const focusElement = useCallback((element: HTMLElement | null | undefined) => {
    const usable = usableFocus(element);
    if (!usable) return false;
    usable.focus();
    return document.activeElement === usable;
  }, [usableFocus]);
  const focusBack = useCallback((preferred?: HTMLElement | null) => {
    const chosenRow = root.current?.querySelector<HTMLElement>('.qr-row[aria-current="true"]') ?? null;
    const candidates = [
      preferred,
      chosenRow,
      field.current,
      root.current?.querySelector<HTMLElement>('.qr-whole .primary') ?? null,
      root.current,
    ];
    for (const candidate of candidates) {
      if (focusElement(candidate)) return true;
    }
    return false;
  }, [focusElement]);

  // A delayed focus waits for the next draw, so the new row or screen is
  // already in the page before its element is looked for. Still never takes
  // the keyboard from Search, Preview, About or another layer.
  type FocusWish = { id: number; selectors?: string[]; run?: () => void; onlyIfLost?: boolean };
  const [focusWish, setFocusWish] = useState<FocusWish | null>(null);
  const wantedFocus = useRef<FocusWish | null>(null);
  const focusSeq = useRef(0);
  const focusAfterDraw = useCallback((target: string[] | (() => void), onlyIfLost = false) => {
    const id = ++focusSeq.current;
    const wish: FocusWish = typeof target === 'function' ? { id, run: target, onlyIfLost } : { id, selectors: target, onlyIfLost };
    wantedFocus.current = wish;
    setFocusWish(wish);
  }, []);
  useEffect(() => {
    // A wish belongs to the render that queued it. A passive effect still
    // pending from an earlier screen must not consume it before the layer has
    // actually closed.
    if (!focusWish || wantedFocus.current?.id !== focusWish.id) return;
    if (!focusFree()) {
      wantedFocus.current = null;
      return;
    }
    if (focusWish.onlyIfLost && !focusIsLost(root.current)) {
      wantedFocus.current = null;
      return;
    }
    if (focusWish.run) {
      wantedFocus.current = null;
      focusWish.run();
      return;
    }
    for (const selector of focusWish.selectors ?? []) {
      const element = root.current?.querySelector<HTMLElement>(selector);
      if (!element) continue;
      // A button still disabled while a read finishes keeps the wish until it
      // can take the keyboard on a later draw, unless the person acts first.
      if (element.matches(':disabled')) return;
      wantedFocus.current = null;
      element.focus();
      return;
    }
    wantedFocus.current = null;
  });

  useEffect(() => {
    root.current?.focus();
    void store.load();
    return () => store.close();
  }, [store]);

  // The queue writes the true sign-in answer into the record when its full
  // check finishes. Reload the safe list so this open screen learns it.
  useEffect(() => {
    let live = true;
    let stop: (() => void) | undefined;
    onOcrProgress((progress) => {
      if (!live) return;
      const finished = progress.files.some((file) =>
        ['done', 'partial', 'noText', 'failed', 'needsPassword'].includes(file.state),
      );
      if (!progress.files.length || finished) void store.load();
    })
      .then((off) => {
        if (live) stop = off;
        else off();
      })
      .catch(() => {});
    return () => {
      live = false;
      stop?.();
    };
  }, [store]);

  // Not at once: the Q that opened the view is still on its way and would be typed into the field.
  useEffect(() => {
    const soon = setTimeout(() => {
      if (wantedFocus.current) return;
      const active = document.activeElement;
      if (!focusFree()) return;
      if (active instanceof HTMLElement && active !== field.current && active !== root.current && root.current?.contains(active)) return;
      field.current?.focus();
    });
    return () => clearTimeout(soon);
  }, [focusFree]);

  useEffect(() => {
    if (state.status !== 'failed' || !focusIsLost(root.current)) return;
    root.current?.querySelector<HTMLElement>('.qr-whole .primary')?.focus();
  }, [state.status]);

  useEffect(() => {
    if (initialApplied.current || state.status !== 'ready' || !initialSha) return;
    const target = state.records.find((record) => record.sha256 === initialSha);
    if (!target) return;
    initialApplied.current = true;
    chosenNow.current = target.sha256;
    setChosen(target.sha256);
    setAt(0);
    setQuery('');
  }, [initialSha, state.status, state.records]);

  const drop = useSyncExternalStore(subscribeDrop, pendingDrop);
  const dropWasOpen = useRef(false);
  useLayoutEffect(() => {
    if (drop && !dropWasOpen.current) {
      dropOrigin.current = captureFocus(document.activeElement);
      dropWasOpen.current = true;
    } else if (!drop && dropWasOpen.current) {
      dropWasOpen.current = false;
    }
  }, [drop, captureFocus]);
  const [undone, setUndone] = useState<string | null>(null);
  useEffect(() => {
    if (!drop) return;
    setFull(null);
    setChoice(null);
    setUndone(null);
    void store.load();
  }, [drop, store]);
  const endDrop = (then?: () => void) => {
    clearDrop();
    focusAfterDraw(() => {
      if (then) then();
      else focusBack(dropOrigin.current);
    }, true);
  };

  /** Enter pressed before the list had arrived is kept, not lost. */
  const waiting = useRef(false);
  useEffect(() => {
    if (state.status !== 'ready' || !waiting.current) return;
    waiting.current = false;
    void go();
  }, [state.status]);

  useEffect(() => {
    setAt(0);
    if (!chosen) return;
    void store.open(chosen.sha256);
  }, [store, chosen?.sha256]);

  const editing = !!chosen && editingId === chosen.sha256;
  const select = (record: QrRecord) => {
    chosenNow.current = record.sha256;
    setChosen(record.sha256);
    setAt(0);
    setEditing(null);
  };
  // Another code is shown now. A keyboard left on a row or on “This is not a code” would act on
  // the wrong one at the next Enter, so it goes to the row of the code shown. Someone typing is left alone.
  const followCode = () => focusAfterDraw(() => {
    if (focusIsLost(root.current) || document.activeElement?.closest('.qr-row, .qr-not-code')) focusBack(null);
  });

  // A changed name or kind, or putting a picture back on the desk, can be taken back.
  const answers = useRef<Answer[]>([]);
  const [said, setSaid] = useState<Message | null>(null);
  const hush = useCallback(() => setSaid(null), []);
  const told = (message: string, undo = false) => setSaid((old) => ({ id: (old?.id ?? 0) + 1, message, ms: 8000, undo }));
  const changed = async (before: QrRecord) => {
    // Undo needs the picture's number, which may still be on its way.
    const picture = await store.open(before.sha256);
    if (picture !== 'failed') answers.current.push({ kind: 'labels', id: picture.id, sha256: before.sha256 });
    told('Name and kind saved.', picture !== 'failed');
  };
  const taking = useRef(false);
  const takeBack = async () => {
    // A second press while the first is on its way must not take back a second change.
    if (taking.current) return;
    const last = answers.current.pop();
    if (!last) return;
    taking.current = true;
    try {
      await undoFiling(last.id);
      await store.load();
      const restored = store.getState().records.find((record) => record.sha256 === last.sha256) ?? null;
      if (restored) select(restored);
      told('Taken back.');
      followCode();
    } catch (error) {
      answers.current.push(last);
      told(qrErrorMessage(error, last.kind === 'not-code' ? 'Ligpit couldn’t put this picture back. Nothing was changed.' : 'Ligpit couldn’t take that back. Nothing was changed.'), true);
    } finally {
      taking.current = false;
    }
  };

  const show = (record: QrRecord, allowSealed = false, from?: HTMLElement | null) => {
    const sealed = holdsSignIn(record, state.opened[record.sha256]);
    if (sealed !== false && !allowSealed) {
      chosenNow.current = record.sha256;
      setChosen(record.sha256);
      setChoice(null);
      focusAfterDraw(['.qr-say .primary']);
      return;
    }
    if (!full) {
      opener.current = choice ? null : (captureFocus(from) ?? captureFocus(document.activeElement));
    }
    const same = chosen?.sha256 === record.sha256;
    chosenNow.current = record.sha256;
    setChosen(record.sha256);
    if (!same) setAt(0);
    setEditing(null);
    setChoice(null);
    setFull(record.sha256);
  };
  const leave = () => {
    setFull(null);
    setChoice(null);
    focusAfterDraw(() => {
      focusBack(opener.current);
    }, true);
  };
  const leaveEdit = () => {
    setEditing(null);
    focusAfterDraw(() => {
      const origin = usableFocus(editOrigin.current)
        ?? (editFromChange.current ? root.current?.querySelector<HTMLElement>('.qr-change') ?? null : null);
      focusBack(origin);
    }, true);
  };

  /** Enter on a name: the code itself, unless there is something to read or choose first. */
  const go = async () => {
    if (!chosen) return;
    const record = chosen;
    const knownSealed = holdsSignIn(record, state.opened[record.sha256]);
    if (knownSealed === true) return focusAfterDraw(['.qr-say .primary']);
    const set = alike(found, record);
    if (knownSealed === false && set.length > 1) {
      opener.current = usableFocus(document.activeElement);
      return setChoice(set);
    }
    const opened = await store.open(record.sha256);
    // The person may have typed on, or moved to another code, while the picture was read.
    if (field.current?.value !== query || chosenNow.current !== record.sha256) return;
    if (opened === 'failed' || !opened.codes.length) return focusAfterDraw(['.qr-say button']);
    if (holdsSignIn(record, opened) !== false) return focusAfterDraw(['.qr-say .primary']);
    if (set.length > 1) {
      opener.current = usableFocus(document.activeElement);
      return setChoice(set);
    }
    if (opened.codes.length > 1) return focusAfterDraw(['.qr-which button']);
    show(record, true);
  };

  const notCode = async () => {
    if (!chosen || moving || !opened || opened === 'failed') return;
    const record = chosen;
    const id = opened.id;
    setMoving(true);
    try {
      await store.notCode(id, record.sha256);
      answers.current.push({ kind: 'not-code', id, sha256: record.sha256 });
      const remaining = store.getState().records;
      const typed = queryNow.current;
      let matches = find(remaining, typed);
      if (!matches.length && remaining.length && typed) {
        setQuery('');
        matches = KINDS.flatMap((kind) => remaining.filter((recordItem) => recordItem.kind === kind));
      }
      const next = matches[0] ?? (remaining.length ? KINDS.flatMap((kind) => remaining.filter((r) => r.kind === kind))[0] : null) ?? null;
      if (next) {
        chosenNow.current = next.sha256;
        setChosen(next.sha256);
        setAt(0);
      } else {
        chosenNow.current = null;
        setChosen(null);
      }
      told('Moved to Inbox. It is no longer in QR codes.', true);
      followCode();
    } catch (error) {
      told(qrErrorMessage(error, 'Ligpit couldn’t move this picture to Inbox. Nothing was changed.'));
    } finally {
      setMoving(false);
    }
  };

  const keys = useRef<(event: KeyboardEvent) => void>(() => {});
  keys.current = (event) => {
    // Search or a preview opened over this page keeps its own keys.
    const over = [...document.querySelectorAll('[role="dialog"]')].some((layer) => !root.current!.contains(layer));
    if (over) return;
    const command = event.metaKey || event.ctrlKey;
    const take = () => {
      event.preventDefault();
      event.stopPropagation();
    };
    if (event.key === 'Tab') {
      // Only the full screen and the chooser hold the keyboard; otherwise Tab reaches the top bar.
      const layer = root.current!.querySelector<HTMLElement>('[aria-modal="true"]');
      if (!layer) return;
      const stops = [...layer.querySelectorAll<HTMLElement>('button, input')].filter((e) => e.tabIndex >= 0 && !e.closest('[inert]'));
      const now = stops.indexOf(document.activeElement as HTMLElement);
      const next = now < 0 ? 0 : (now + (event.shiftKey ? -1 : 1) + stops.length) % stops.length;
      take();
      stops[next]?.focus();
      return;
    }
    if (event.key === 'Escape') {
      take();
      if (drop) endDrop();
      else if (full || choice) leave();
      else if (editing) {
        leaveEdit();
      } else if (query) {
        setQuery('');
        field.current?.focus();
      } else onClose();
      return;
    }
    if (drop) {
      if (command && event.key.toLowerCase() === 'z') {
        take();
        root.current!.querySelector<HTMLButtonElement>('.qr-undo')?.click();
      }
      return;
    }
    if (command && !event.shiftKey && event.key.toLowerCase() === 'z') {
      // In a field, Undo is about the typing.
      if (full || choice || (event.target as HTMLElement).matches?.('input, textarea')) return;
      take();
      if (!event.repeat) takeBack();
      return;
    }
    if (command || event.altKey) return;
    // A held Enter must not run on from the search field into the full screen.
    if (event.key === 'Enter' && event.repeat) return take();
    if (choice) {
      const record = choice[Number(event.key) - 1];
      if (record) {
        take();
        show(record);
      }
      return;
    }
    if (full) {
      if (event.key === 'ArrowLeft' || event.key === 'ArrowRight') {
        const record = state.records.find((r) => r.sha256 === full)!;
        const set = alike(state.records, record);
        if (set.length < 2) return;
        take();
        const step = event.key === 'ArrowRight' ? 1 : set.length - 1;
        show(set[(set.indexOf(record) + step) % set.length]!, true);
      }
      return;
    }
    const target = event.target as HTMLElement;
    if (target === field.current) {
      if (event.key === 'Enter' && query.trim()) {
        take();
        if (state.status === 'loading') waiting.current = true;
        else void go();
      } else if (event.key === 'ArrowDown') {
        take();
        focusAfterDraw(['.qr-row[aria-current="true"]']);
      }
      return;
    }
    if (target.matches('input')) return;
    // A letter typed anywhere starts a name, also in the instant before the field has focus.
    if (event.key.length === 1 && event.key !== ' ' && event.key !== '/' && !editing) field.current?.focus();
    if (event.key === 'Enter' && target.matches('.qr-row')) {
      take();
      void go();
    } else if (event.key === '/') {
      take();
      field.current?.focus();
    } else if (target.matches('.qr-row') && /^Arrow(Up|Down)$/.test(event.key)) {
      take();
      const rows = [...root.current!.querySelectorAll<HTMLElement>('.qr-row')];
      const next = rows[rows.indexOf(target) + (event.key === 'ArrowDown' ? 1 : -1)];
      next?.focus();
      next?.click();
    }
  };
  useEffect(() => {
    const dropWish = () => {
      wantedFocus.current = null;
    };
    const listen = (event: KeyboardEvent) => {
      dropWish();
      keys.current(event);
    };
    const dropOnFocus = (event: FocusEvent) => {
      const target = event.target;
      if (!(target instanceof HTMLElement)) return;
      // A dialog closing, or its own mount effect focusing it, can move focus
      // to the body or to a layer; that is not the person moving the keyboard.
      if (target === document.body || target === document.documentElement || target === root.current) return;
      if (target.closest('[aria-modal="true"], .qr-full, .qr-pick, .qr-drop')) return;
      dropWish();
    };
    window.addEventListener('keydown', listen, true);
    window.addEventListener('pointerdown', dropWish, true);
    window.addEventListener('mousedown', dropWish, true);
    window.addEventListener('click', dropWish, true);
    window.addEventListener('touchstart', dropWish, true);
    window.addEventListener('input', dropWish, true);
    document.addEventListener('focusin', dropOnFocus, true);
    return () => {
      window.removeEventListener('keydown', listen, true);
      window.removeEventListener('pointerdown', dropWish, true);
      window.removeEventListener('mousedown', dropWish, true);
      window.removeEventListener('click', dropWish, true);
      window.removeEventListener('touchstart', dropWish, true);
      window.removeEventListener('input', dropWish, true);
      document.removeEventListener('focusin', dropOnFocus, true);
    };
  }, []);

  const opened = chosen ? state.opened[chosen.sha256] : undefined;
  const codes = opened && opened !== 'failed' ? opened.codes : [];
  const several = codes.length > 1;
  const code: QrFound | undefined = codes[at] ?? codes[0];
  // On a paper with several codes, the words are about the code that is picked.
  const shown = chosen && several && code ? { ...chosen, ...code } : chosen;
  const unread = !!opened && opened !== 'failed' && !codes.length;
  // A chosen picture waits for qr_open before its first draw, so a stale
  // record that wrongly says "no" can never show a sign-in code openly.
  const chosenSealed = chosen
    ? state.opened[chosen.sha256] === undefined && chosen.contains_sign_in_code === false
      ? null
      : holdsSignIn(chosen, opened)
    : null;

  const fullRecord = full && chosen?.sha256 === full ? chosen : undefined;
  const fullOpened = full ? state.opened[full] : undefined;
  const fullCodes = fullOpened && fullOpened !== 'failed' ? fullOpened.codes : [];
  const fullCode = fullCodes[at] ?? fullCodes[0];
  const layered = !!(fullRecord || choice || drop);

  return (
    <div className="qr" role="region" aria-label="QR codes" tabIndex={-1} ref={root}>
      <div className="qr-base" inert={layered}>
        <PlaceHead title="QR codes" onBack={onClose}>
          {state.status !== 'failed' && !(state.status === 'ready' && !state.records.length) && (
            <label className="qr-findbox">
              <Icon name="search" />
              <input
                ref={field}
                className="qr-find"
                type="search"
                value={query}
                placeholder="Type a name, then press Enter"
                aria-label="Find a code by name, app or kind"
                dir="auto"
                autoComplete="off"
                spellCheck={false}
                onChange={(e) => {
                  chosenNow.current = null;
                  setQuery(e.target.value);
                  setChosen(null);
                  setEditing(null);
                }}
              />
            </label>
          )}
          {state.records.length > 0 && <span className="mono qr-count">{state.records.length === 1 ? '1 code' : `${state.records.length.toLocaleString('en-US')} codes`}</span>}
        </PlaceHead>

        {state.status === 'loading' && <p className="qr-whole" role="status">Opening your codes…</p>}
        {state.status === 'failed' && (
          <div className="qr-whole">
            <p role="alert">{state.error ?? 'Ligpit couldn’t read your codes. Your files are unchanged.'}</p>
            <button type="button" className="primary" onClick={() => void store.load()}>
              Try again
            </button>
          </div>
        )}
        {undone && <p className="qr-undone">{undone}</p>}
        {state.status === 'ready' && !state.records.length && (
          <div className="qr-whole">
            <span className="qr-blank" aria-hidden="true">
              <i />
              <i />
              <i />
            </span>
            <h2>No codes yet</h2>
            <p>Add a screenshot or photo of a QR code. Ligpit reads it on this computer.</p>
            <button type="button" className="primary large" autoFocus onClick={onAddFiles}>
              Add files
            </button>
          </div>
        )}

        {state.status === 'ready' && state.records.length > 0 && (
          <div className="qr-body">
            <nav className={`qr-list${state.records.length > 60 ? ' long' : ''}`} aria-label="Codes by kind">
              {!found.length && <p className="qr-none">No code matches that. Try a name, an app or a kind.</p>}
              {KINDS.map((kind) => {
                const these = found.filter((r) => r.kind === kind);
                if (!these.length) return null;
                return (
                  <section key={kind} aria-label={KIND_NAME[kind]}>
                    <h2>
                      {KIND_NAME[kind]} <span className="mono" aria-hidden="true">{these.length}</span>
                    </h2>
                    {these.map((record) => (
                      <button
                        key={record.sha256}
                        type="button"
                        className={`qr-slip qr-row k-${record.kind}`}
                        aria-current={record === chosen}
                        tabIndex={record === chosen ? 0 : -1}
                        onClick={(event) => {
                          const wasEditing = editing;
                          select(record);
                          focusAfterDraw(() => {
                            focusBack(wasEditing ? editOrigin.current : event.currentTarget);
                          });
                        }}
                        onDoubleClick={(event) => show(record, false, event.currentTarget)}
                      >
                        <span className="qr-row-words">
                          <strong title={rowTitle(record)}>
                            <bdi>{rowTitle(record)}</bdi>
                          </strong>
                          <span>{sub(record)}</span>
                          <Marked code={record} />
                        </span>
                        <CodePicture
                          store={store}
                          sha256={record.sha256}
                          maxPx={120}
                          lazy
                          sealed={
                            record === chosen &&
                            state.opened[record.sha256] === undefined &&
                            record.contains_sign_in_code === false
                              ? null
                              : holdsSignIn(record, state.opened[record.sha256])
                          }
                        />
                      </button>
                    ))}
                  </section>
                );
              })}
            </nav>

            <section className="qr-stage" aria-label="The chosen code">
              {chosen && shown && (
                <div key={chosen.sha256} className={`qr-slip qr-sheet k-${shown.kind}${unread ? ' unread' : ''}`}>
                  <span className="qr-tag">{KIND_NAME[shown.kind]}</span>
                  <strong>
                    <bdi>{rowTitle(shown)}</bdi>
                  </strong>
                  <span className="qr-sub">
                    {[shown.app_label === rowTitle(shown) ? null : shown.app_label, shortTail(shown)].filter(Boolean).join(' · ')}
                  </span>
                  {chosenSealed !== false ? (
                    <span className="qr-hole">
                      <span className="qr-seal">Sealed</span>
                    </span>
                  ) : (
                    <span className="qr-hole">
                      <span className="qr-page">
                        <CodePicture
                          store={store}
                          sha256={chosen.sha256}
                          maxPx={FULL_PX}
                          sealed={chosenSealed}
                        />
                        {several &&
                          codes.map((each, i) => (
                            <span
                              key={i}
                              className="qr-box"
                              data-on={each === code}
                              aria-hidden="true"
                              style={{
                                left: `${each.box.x * 100}%`,
                                top: `${each.box.y * 100}%`,
                                width: `${each.box.width * 100}%`,
                                height: `${each.box.height * 100}%`,
                              }}
                            >
                              <b>{i + 1}</b>
                            </span>
                          ))}
                      </span>
                    </span>
                  )}
                </div>
              )}
            </section>

            <section className="qr-say" aria-label="About this code">
              {chosen && shown && (
                <div key={`${chosen.sha256}:${at}`} className="qr-say-in">
                  {editing ? (
                    <EditLabels
                      store={store}
                      record={chosen}
                      onChanged={changed}
                      onDone={() => leaveEdit()}
                    />
                  ) : (
                    <Words
                      store={store}
                      record={chosen}
                      shown={shown}
                      several={several ? codes : null}
                      at={at}
                      onAt={setAt}
                      opened={opened}
                      openError={state.openErrors[chosen.sha256] ?? null}
                      sealed={chosenSealed !== false}
                      twins={alike(state.records, chosen).filter((r) => r !== chosen)}
                      onSee={(record) => {
                        setQuery('');
                        select(record);
                        focusAfterDraw(['.qr-say .primary']);
                      }}
                      onShow={(button) => show(chosen, true, button)}
                      onEdit={(button) => {
                        editOrigin.current = captureFocus(button) ?? captureFocus(document.activeElement);
                        editFromChange.current = true;
                        // The code being named stays in front, whatever the list reads next.
                        setChosen(chosen.sha256);
                        setEditing(chosen.sha256);
                        focusAfterDraw(['.qr-edit input']);
                      }}
                      onNotCode={() => void notCode()}
                      canNotCode={!!opened && opened !== 'failed'}
                      moving={moving}
                    />
                  )}
                </div>
              )}
            </section>
          </div>
        )}
        <span className="sr" role="status">
          {undone ?? (query ? `${found.length} ${found.length === 1 ? 'code' : 'codes'} found` : '')}
        </span>
      </div>

      {drop && state.status === 'ready' && (
        <DropSorted
          key={drop.sha256s.join()}
          store={store}
          records={state.records.filter((r) => drop.sha256s.includes(r.sha256))}
          papers={drop.papers ?? 0}
          notAdded={drop.notAdded ?? 0}
          duplicates={drop.duplicates ?? 0}
          undoTotal={drop.ids?.length ?? state.records.filter((r) => drop.sha256s.includes(r.sha256)).length}
          onDone={() => endDrop()}
          onName={(record) =>
            endDrop(() => {
              editOrigin.current = null;
              editFromChange.current = false;
              setQuery('');
              select(record);
              setEditing(record.sha256);
              focusAfterDraw(['.qr-edit input']);
            })
          }
          onUndo={async () => {
            const result = await drop.undo();
            await store.load();
            const n = drop.sha256s.length;
            const papers = drop.papers ?? 0;
            if (result && 'stayed' in result && result.stayed.length > 0) {
              setUndone(result.message ?? 'Ligpit couldn’t take all of them back. Nothing was deleted.');
              return;
            }
            const codesWords = `${n} ${n === 1 ? 'screenshot' : 'screenshots'}`;
            const paperWords = papers ? ` and ${papers} ${papers === 1 ? 'paper' : 'papers'}` : '';
            setUndone(`Undone. ${codesWords}${paperWords} ${papers ? 'were' : n === 1 ? 'was' : 'were'} taken back.`);
            endDrop();
          }}
        />
      )}
      {choice && <Chooser store={store} set={choice} onPick={(record) => show(record)} onBack={leave} />}
      {fullRecord && (
        <FullCode
          key={fullRecord.sha256}
          store={store}
          sha256={fullRecord.sha256}
          crop={fullCodes.length > 1 && fullCode ? fullCode.box : undefined}
          name={fullCodes.length > 1 && fullCode ? codeName(fullCode) : fullName(state.records, fullRecord)}
          others={alike(state.records, fullRecord).length > 1}
          marks={markWords(fullCodes.length > 1 && fullCode ? fullCode : fullRecord)}
          onClose={leave}
        />
      )}
      <Slip slip={said} onDone={hush} onUndo={() => void takeBack()} live />
    </div>
  );
}

/** Single use, expiry and a fixed amount. Marks, not promises. */
function Marked({ code }: { code: QrRecord }) {
  const words = markWords(code);
  if (!words.length) return null;
  return (
    <span className="qr-marks">
      {words.map((word) => (
        <span key={word}>{word}</span>
      ))}
    </span>
  );
}

interface WordsProps {
  store: QrStore;
  record: QrRecord;
  shown: QrRecord | (QrRecord & QrFound);
  several: QrFound[] | null;
  at: number;
  onAt: (at: number) => void;
  opened: ReturnType<QrStore['getState']>['opened'][string] | undefined;
  openError: string | null;
  sealed: boolean;
  twins: QrRecord[];
  onSee: (record: QrRecord) => void;
  onShow: (button?: HTMLElement) => void;
  onEdit: (button?: HTMLElement) => void;
  onNotCode: () => void;
  canNotCode: boolean;
  moving: boolean;
}

function Words({
  store,
  record,
  shown,
  several,
  at,
  onAt,
  opened,
  openError,
  sealed,
  twins,
  onSee,
  onShow,
  onEdit,
  onNotCode,
  canNotCode,
  moving,
}: WordsProps) {
  const [note, setNote] = useState<string | null>(null);
  const [fullAddress, setFullAddress] = useState(false);
  const openLink = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (fullAddress && focusIsLost()) openLink.current?.focus();
  }, [fullAddress]);
  const codes = opened && opened !== 'failed' ? opened.codes : [];
  const link = (codes[at] ?? codes[0])?.link ?? null;
  const unread = !!opened && opened !== 'failed' && !codes.length;
  const facts = [KIND_NAME[shown.kind], ...plainDetails(shown)];

  const open = () => {
    setNote(null);
    qrOpenLink(record.sha256, at).then(
      () => setNote('Opened in your browser.'),
      (error: unknown) => setNote(qrErrorMessage(error, 'Ligpit couldn’t open that link. Nothing was opened.')),
    );
  };
  const again = () => void store.open(record.sha256);
  const change = (
    <button type="button" className="tb qr-change" onClick={(event) => onEdit(event.currentTarget)}>
      Change the name or kind
    </button>
  );
  const notCodeButton = (
    <button type="button" className="tb qr-not-code" disabled={!canNotCode} aria-disabled={!canNotCode || moving} onClick={() => canNotCode && !moving && onNotCode()}>
      This is not a code
    </button>
  );

  if (opened === 'failed') {
    return (
      <>
        <p className="sentence">Ligpit couldn’t open this picture.</p>
        <p role="alert">{openError ?? 'Ligpit couldn’t open this picture. It may have been moved or renamed.'}</p>
        <div className="qr-acts">
          <button type="button" className="primary" onClick={again}>
            Try again
          </button>
        </div>
      </>
    );
  }
  if (unread) {
    return (
      <>
        <p className="sentence">Ligpit could not read the code in this picture.</p>
        <p>Your file is unchanged. Add a sharper, straight screenshot of the code, or name this one yourself.</p>
        <div className="qr-acts">
          <button type="button" className="secondary qr-change" onClick={(event) => onEdit(event.currentTarget)}>
            Name it myself
          </button>
          <button type="button" className="secondary" onClick={(event) => onShow(event.currentTarget)}>
            Show the picture
          </button>
          {notCodeButton}
        </div>
      </>
    );
  }

  return (
    <>
      <p className="sentence" data-len={sentence(shown).flat().join('').length > 90 ? 'dense' : undefined}>
        {sentence(shown).map((part, i) =>
          Array.isArray(part) ? (
            <bdi key={i} className="qr-name">
              {part[0]}
            </bdi>
          ) : (
            part
          ),
        )}
      </p>
      <p className="qr-facts mono">{facts.join(' · ')}</p>
      <Marked code={shown} />

      {several && (
        <div className="qr-which" role="group" aria-label="Codes on this paper">
          <p>This paper has {several.length} codes. Pick the one to show.</p>
          {several.map((each, i) => (
            <button key={i} type="button" className="secondary" aria-pressed={i === at} onClick={() => onAt(i)}>
              <b className="mono">{i + 1}</b> {codeName(each)}
            </button>
          ))}
        </div>
      )}
      {twins.length > 0 && (
        <div className="qr-note">
          <p>
            {twins.length + 1} {KIND_NAME[record.kind].toLowerCase()} codes are named <bdi>{record.person_label}</bdi>. Check the{' '}
            {record.kind === 'payment' ? 'app and the last digits' : 'details'} before you show one.
          </p>
          {twins.map((twin) => (
            <button key={twin.sha256} type="button" className="secondary" onClick={() => onSee(twin)}>
              See the {(twin.app_label !== record.app_label ? twin.app_label : null) ?? shortTail(twin) ?? 'other'} one
            </button>
          ))}
        </div>
      )}
      {(sealed || shown.kind === 'sign_in_code') && (
        <div className="qr-note">
          <p>Anyone who scans this can get your login codes for this account. Show it only to your own phone.</p>
        </div>
      )}
      {shown.kind === 'wifi' && <p>The password stays inside the picture. Ligpit does not write it down or connect for you.</p>}

      {link && (
        <div className="qr-link">
          <p>
            It goes to <b>{link.host}</b>.
          </p>
          {link.flags.user_info_before_host && <p className="qr-note">The words before the @ are not the site. The site is {link.host}.</p>}
          {link.flags.lookalike_letters && <p className="qr-note">This site name uses letters that look like other letters. Read it closely.</p>}
          {link.flags.not_https && <p className="qr-note">This address is not encrypted. Others on the network can read what you send.</p>}
          {fullAddress ? (
            <>
              <p className="qr-facts">The address:</p>
              <p className="qr-url mono" dir="ltr">
                {addressParts(link).map((part, i) =>
                  i === 1 ? (
                    <Fragment key={i}>
                      <wbr />
                      <mark>{part}</mark>
                    </Fragment>
                  ) : (
                    part
                  ),
                )}
              </p>
              {withoutSecrets(link.address) !== link.address && <p className="qr-facts">Parts that may be private show as •••.</p>}
            </>
          ) : (
            <button type="button" className="secondary" onClick={() => setFullAddress(true)}>
              Show the full address
            </button>
          )}
          <button ref={openLink} type="button" className="secondary" onClick={open}>
            Open this link
          </button>
          <p role="status" className="qr-facts">
            {note}
          </p>
        </div>
      )}

      <div className="qr-acts">
        <button type="button" className="primary large" disabled={!opened} onClick={(event) => onShow(event.currentTarget)}>
          {sealed || shown.kind === 'sign_in_code' ? 'Show it anyway' : 'Show the code'}
        </button>
        {change}
        {notCodeButton}
      </div>
    </>
  );
}
