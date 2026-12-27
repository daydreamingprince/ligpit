import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore, type MouseEvent, type ReactNode } from 'react';
import { createDeskStore, useDesk, type DeskStore } from './features/desk/deskStore';
import { Drawers } from './features/desk/Drawers';
import { EmptyDesk } from './features/desk/EmptyDesk';
import { flight } from './features/desk/FilingAnimation';
import { Paper } from './features/desk/Paper';
import { plainSentence, stateOf } from './features/desk/paperModel';
import { listenForSound } from './features/desk/sounds';
import { Pile } from './features/desk/Pile';
import { Sentence } from './features/desk/Sentence';
import { useSize } from './features/desk/useSize';
import { WaitingGrid } from './features/desk/WaitingGrid';
import { FolderNotices } from './features/recovery/FolderNotices';
import { RemoveLayer } from './features/remove/RemoveLayer';
import { DropOverlay } from './features/intake/DropOverlay';
import { KnownPapers, papersNow, placeOf } from './features/intake/KnownPapers';
import { useHasRead } from './features/intake/useHasRead';
import { FirstRun } from './features/setup/FirstRun';
import { FolderProblem } from './features/setup/FolderProblem';
import { SyncNote } from './features/setup/SyncNote';
import { Slip } from './features/shell/Slip';
import { TopBar } from './features/shell/TopBar';
import { isMac } from './features/shell/platform';
import { ShelfView } from './features/look/ShelfView';
import { MoneyBook } from './features/moneypage/MoneyBook';
import { PdfDesk } from './features/pdftools/PdfDesk';
import { realCore } from './features/pdftools/real';
import { PDF_PAGES } from './features/pdftools/switch';
import { QrView } from './features/qr/QrView';
import { PLACE_KEYS, PLACES, type Place } from './features/shell/places';
import { Preview } from './features/look/Preview';
import { Search, type Recent } from './features/look/Search';
import { ComingUp } from './features/reminders/ComingUp';
import { DeskCalendar } from './features/reminders/DeskCalendar';
import { createRemindersStore } from './features/reminders/store';
import { capitalize, titleFromFilename } from './features/desk/format';
import { getFile, onFileDrop, onImportProgress, onOcrProgress, onWindowVisibility, openLink, pickFiles, recentFilings, SHELVES, windowVisibilityGet, type AboutLink, type FileView, type Shelf } from './lib/ipc';
import { pendingDrop, subscribeDrop } from './features/qr/drop';
import { UpdateSlip } from './features/update/UpdateSlip';
import { isRealUpdateSource } from './features/update/real';
import type { UpdateSource } from './features/update/state';
import { WhatsNew } from './features/whatsnew/WhatsNew';
import { SnapPanel } from './features/snap/SnapPanel';
import { PHONE_SNAP } from './features/snap/switch';

const SHOW_REFRESH_WAIT_MS = 300;

const typing = (target: EventTarget | null) =>
  target instanceof HTMLElement && (target.isContentEditable || target.matches('input, textarea, select, [contenteditable]'));

const focusDesk = () => document.querySelector<HTMLElement>('.win')?.focus();

// A letter or a digit is a command only on the desk itself, the paper or a list of papers. On a
// button, link or field it may be a slip, or a word said to voice control.
const onDesk = (target: EventTarget | null) =>
  !(target instanceof Element) || target.matches('.sheet') || !target.closest('button, a, input, textarea, select, [contenteditable]');

/**
 * After a word or a drawer is settled the keyboard stays with the sentence: Tab goes on to its
 * words and File it, and Enter and the drawer numbers still work.
 */
const focusSentence = () => {
  const say = document.querySelector<HTMLElement>('.say');
  if (!say) return focusDesk();
  say.tabIndex = -1;
  // The sentence is a region, not a control: it may hold focus for a screen reader, with no frame.
  say.style.outline = 'none';
  say.focus();
};

/** The sentence's own call, which it also makes as it leaves with the keyboard still in it. */
const doneWithWord = () => (document.querySelector('.say')?.contains(document.activeElement) ? focusDesk() : focusSentence());

function recentRow(file: FileView): Recent {
  const word = file.shelf === 'Receipts' ? 'receipt' : file.shelf === 'Warranties' ? 'warranty' : file.shelf === 'Bills' ? 'bill' : '';
  const item = file.item?.trim();
  const store = file.store?.trim();
  const title = item
    ? `${capitalize(word ? `${item} ${word}` : item)}${store ? `, ${store}` : ''}`
    : titleFromFilename(file.filename);
  return { id: file.id, title, shelf: file.shelf, date: file.date };
}

/** The desk itself. Measured from its own first render, however long it took to appear. */
function Spread({ children }: { children: (height: number) => ReactNode }) {
  const desk = useRef<HTMLDivElement>(null);
  const { height } = useSize(desk, 1200, 520);
  return (
    <div className="desk" ref={desk}>
      {children(height)}
    </div>
  );
}

function Desk({ store, onPreview, onChoose, onPdfPages, visible }: { store: DeskStore; onPreview: (id: number) => void; onChoose: () => void; onPdfPages?: (ids: string[]) => void; visible: boolean }) {
  const state = useDesk(store);
  const papers = store.papers();
  const current = papers.find((paper) => paper.id === state.currentId) ?? null;
  const busy = state.progress ? state.progress.running + state.progress.queued : 0;
  const reading = state.progress && busy >= 2 ? { done: state.progress.completed, total: state.progress.total } : null;
  const at = papers.findIndex((paper) => paper.id === state.currentId);
  const next = papers.slice(at + 1).find((p) => stateOf(p.file, false) !== 'reading')?.file ?? null;
  const closeMenu = useCallback(() => store.openMenu(false), [store]);
  const hasRead = useHasRead(store, state.progress);
  const preparing = state.slowRead && !hasRead && isMac();

  // A paper that finishes its reading in front of you is said, as one you step to is. The words
  // about it can arrive a moment after the reading ends, so it waits for those.
  const heard = useRef({ id: 0, waiting: false });
  useEffect(() => {
    if (!current) return;
    const waiting = !current.ready;
    if (heard.current.id === current.id && heard.current.waiting && !waiting) store.announce(plainSentence(current));
    heard.current = { id: current.id, waiting };
  }, [store, current]);

  if (!current) return <EmptyDesk filed={state.filed} onChoose={onChoose} />;
  if (state.view === 'all') {
    return (
      <WaitingGrid
        papers={papers}
        currentId={state.currentId}
        filter={state.gridFilter}
        reading={reading}
        onFilter={store.showGrid}
        onBack={() => {
          store.showDesk();
          focusDesk();
        }}
        onOpen={(id) => {
          store.showDesk();
          store.select(id);
          focusDesk();
        }}
      />
    );
  }
  return (
    <Spread>
      {(height) => (
        <>
          <Pile papers={papers} currentId={state.currentId} reading={reading} height={height} onSelect={store.select} onSeeAll={store.showGrid} />
          <Paper
            paper={current}
            next={next}
            pageCount={state.pages[current.id]}
            onLookCloser={onPreview}
            preparing={preparing}
            queued={state.progress?.queued ?? 0}
            onChanged={store.turned}
            visible={visible}
            onKeepQr={() => {
              void store.keepAsQr(current.id).then((kept) => {
                if (!kept) return;
                requestAnimationFrame(() => {
                  const nextKeep = document.querySelector<HTMLElement>('.stage .qr-keep-ask');
                  if (nextKeep) nextKeep.focus();
                  else focusDesk();
                });
              });
            }}
          />
          <Sentence
            paper={current}
            edits={state.edits[current.id] ?? {}}
            menuOpen={state.menuOpen}
            nudge={state.nudge}
            slowRead={preparing}
            alone={papers.every((p) => stateOf(p.file, false) === 'reading')}
            onEdit={(patch) => store.edit(current.id, patch)}
            onRestore={(previous) => store.restore(current.id, previous)}
            onShelf={(shelf) => {
              store.chooseShelf(shelf);
              focusSentence();
            }}
            onMenu={(open) => (open ? store.openMenu(true) : closeMenu())}
            onByHand={() => store.byHand(current.id)}
            onFile={() => store.file(flight)}
            onPdfPages={onPdfPages && current.file.ext.toLowerCase() === 'pdf' ? () => onPdfPages([String(current.id)]) : undefined}
            onDone={doneWithWord}
          />
        </>
      )}
    </Spread>
  );
}

interface AppProps {
  /** Development page only: shows every place and opens a hidden screen for its scenes and browser visits. */
  dev?: boolean;
  devPlace?: Place;
  /** The real update source; only the real app fills this. */
  updates?: UpdateSource;
}

export default function App({ dev = false, devPlace, updates }: AppProps = {}) {
  const [news, setNews] = useState(false);
  const [snap, setSnap] = useState(false);
  const snapOpener = useRef<HTMLElement | null>(null);
  const closeSnap = useCallback(() => {
    const opener = snapOpener.current;
    snapOpener.current = null;
    setSnap(false);
    // The desk is reachable again once this window has gone.
    setTimeout(() => {
      if (opener && opener !== document.body && opener.isConnected) opener.focus();
      else focusDesk();
    });
  }, []);
  const [searching, setSearching] = useState(false);
  const [recent, setRecent] = useState<Recent[]>([]);
  const lastQuery = useRef('');
  const [preview, setPreview] = useState<{ id: number; withText?: boolean; query?: string } | null>(null);
  const [opened, setOpened] = useState<Shelf | null>(null);
  const drawerOpener = useRef<HTMLElement | null>(null);
  const look = useCallback((id: number, withText?: boolean) => setPreview({ id, withText }), []);
  const openDrawer = useCallback((shelf: Shelf) => {
    const active = document.activeElement;
    drawerOpener.current = active instanceof HTMLElement ? active : null;
    setOpened(shelf);
  }, []);
  const backToDesk = useCallback(() => {
    const opener = drawerOpener.current;
    drawerOpener.current = null;
    setOpened(null);
    // The body is what had the keyboard when nothing did, so it is no place to go back to.
    if (opener && opener !== document.body && opener.isConnected) opener.focus();
    else focusDesk();
  }, []);
  const openAboutLink = useCallback((link: AboutLink) => openLink(link), []);
  const store = useMemo(createDeskStore, []);
  const state = useDesk(store);
  const [dropping, setDropping] = useState(false);
  const [rise, setRise] = useState(false);
  const [synced, setSynced] = useState(false);
  const [names, setNames] = useState(false);
  const [windowShown, setWindowShown] = useState(true);
  const [visibilityKnown, setVisibilityKnown] = useState(false);
  const wasShown = useRef(true);
  const visibilityState = useRef<'unknown' | 'shown' | 'hidden' | 'showing'>('unknown');
  const showSequence = useRef(0);
  const showTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const desk = state.phase === 'desk';

  const reminders = useMemo(createRemindersStore, []);
  // Coming Up, Money and QR codes each take the desk's place, below the same top bar.
  const [place, setPlace] = useState<Place | null>(dev ? devPlace ?? null : null);
  const [qrInitial, setQrInitial] = useState<{ sha: string; seq: number } | null>(null);
  const placeOpener = useRef<HTMLElement | null>(null);
  const leave = useCallback(() => {
    const from = placeOpener.current;
    placeOpener.current = null;
    setPlace(null);
    // The desk comes back first; the calendar on it is a new element by then.
    setTimeout(() => {
      const target = from?.isConnected ? from : from?.matches('.deskcal') ? document.querySelector<HTMLElement>('.deskcal') : null;
      if (target) target.focus();
      else focusDesk();
    });
  }, []);
  const go = useCallback((next: Place) => {
    if (place === next) return leave();
    if (!place) placeOpener.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    setPreview(null);
    setSearching(false);
    setOpened(null);
    setQrInitial(null);
    store.openMenu(false);
    // A filing slip offers Undo, which would reach a desk that is out of sight.
    if (store.getState().slip?.undo) store.hideSlip();
    // A place in front leaves nothing of Phone Snap listening behind.
    snapOpener.current = null;
    setSnap(false);
    setPlace(next);
  }, [place, leave, store]);
  const pdfCore = useMemo(realCore, []);
  const [pdfStart, setPdfStart] = useState<string[] | null>(null);
  const pdfOpener = useRef<HTMLElement | null>(null);
  const closePdfPages = useCallback(() => {
    const from = pdfOpener.current;
    pdfOpener.current = null;
    setPdfStart(null);
    setTimeout(() => {
      if (from && from !== document.body && from.isConnected) from.focus();
      else focusDesk();
    });
  }, []);
  const openPdfPages = useCallback((ids: string[]) => {
    if (!PDF_PAGES) return;
    const active = document.activeElement;
    pdfOpener.current = active instanceof HTMLElement ? active : null;
    setPreview(null);
    setSearching(false);
    setOpened(null);
    placeOpener.current = null;
    setPlace(null);
    setQrInitial(null);
    store.openMenu(false);
    if (store.getState().slip?.undo) store.hideSlip();
    snapOpener.current = null;
    setSnap(false);
    setPdfStart(ids);
  }, [store]);
  useEffect(() => {
    if (!desk) return;
    void reminders.load();
    const again = () => void reminders.load();
    window.addEventListener('focus', again);
    return () => window.removeEventListener('focus', again);
  }, [reminders, desk, state.vaultPath, state.filed, state.touched]);

  const pendingQr = useSyncExternalStore(subscribeDrop, pendingDrop);
  const hadQrDrop = useRef(false);
  useEffect(() => {
    if (pendingQr) {
      hadQrDrop.current = true;
      if (desk && place !== 'codes') {
        setPreview(null);
        setSearching(false);
        setOpened(null);
        store.openMenu(false);
        if (store.getState().slip?.undo) store.hideSlip();
        setQrInitial(null);
        setPlace('codes');
      }
    } else if (hadQrDrop.current) {
      hadQrDrop.current = false;
      if (desk) void store.reload();
    }
  }, [pendingQr, desk, place, store]);

  // Tell the real update source when the desk is quiet enough for its question
  // or for a restart, and whether at least one paper has been filed.
  useEffect(() => {
    if (!updates || !isRealUpdateSource(updates)) return;
    const reading = state.progress ? state.progress.running + state.progress.queued > 0 : false;
    const filing = !!state.adding || reading || state.filed.some((entry) => !entry.answered && !entry.undone);
    const hasFiled = state.filed.length > 0 || store.drawers().some((drawer) => drawer.count > 0);
    const dialogOpen = typeof document !== 'undefined' && !!document.querySelector(
      '[role="dialog"], [role="menu"], .preview, .shelfview, .about, .news, .keys-card, .qr-full, .qr-drop, .qr-pick',
    );
    const layerOpen = searching || !!preview || !!opened || !!pdfStart || state.menuOpen || state.view === 'all' || !!place || news || snap || dialogOpen;
    updates.setContext({
      ready: state.phase === 'desk',
      hasFiled,
      filing,
      layerOpen,
      papersBusy: filing,
      windowShown: visibilityKnown && windowShown,
    });
  }, [updates, state.phase, state.adding, state.progress, state.filed, state.files, state.shelves, state.pending, state.view, state.menuOpen, searching, preview, opened, pdfStart, place, news, snap, visibilityKnown, windowShown, store]);

  useEffect(() => {
    if (!searching) return;
    let live = true;
    recentFilings(6)
      .then((files) => {
        if (live) setRecent(files.map(recentRow));
      })
      .catch(() => {
        if (live) setRecent([]);
      });
    return () => {
      live = false;
    };
  }, [searching, state.filed, state.touched]);

  useEffect(() => {
    let live = true;
    const stops: (() => void)[] = [];
    const keep = (stop: () => void) => (live ? stops.push(stop) : stop());
    onOcrProgress(store.progress).then(keep).catch(() => {});
    onImportProgress(store.importProgress).then(keep).catch(() => {});
    onFileDrop((event) => {
      if (event.type === 'enter') setDropping(true);
      else if (event.type === 'leave') setDropping(false);
      else if (event.type === 'drop') {
        setDropping(false);
        // What is said about the drop is on the desk, so nothing may lie over it.
        setPreview(null);
        setSearching(false);
        void store.add(event.paths);
      }
    })
      .then(keep)
      .catch(() => {});
    void store.start();
    return () => {
      live = false;
      stops.forEach((stop) => stop());
    };
  }, [store]);

  useEffect(() => {
    let live = true;
    let stop: (() => void) | null = null;
    const clearShowTimer = () => {
      if (showTimer.current !== null) clearTimeout(showTimer.current);
      showTimer.current = null;
    };
    const reveal = (sequence: number) => {
      if (!live || sequence !== showSequence.current || visibilityState.current !== 'showing') return;
      clearShowTimer();
      visibilityState.current = 'shown';
      setWindowShown(true);
      setVisibilityKnown(true);
    };
    const show = (shown: boolean) => {
      if (!live) return;
      if (!shown) {
        showSequence.current += 1;
        clearShowTimer();
        visibilityState.current = 'hidden';
        setWindowShown(false);
        setVisibilityKnown(true);
        return;
      }
      if (visibilityState.current === 'hidden') {
        showSequence.current += 1;
        const sequence = showSequence.current;
        clearShowTimer();
        visibilityState.current = 'showing';
        reminders.syncToday();
        // Refresh behind the window, but never leave it blank longer than 300 ms.
        void Promise.all([store.checkFolder(true), reminders.load()]).then(
          () => reveal(sequence),
          () => reveal(sequence),
        );
        showTimer.current = setTimeout(() => reveal(sequence), SHOW_REFRESH_WAIT_MS);
        return;
      }
      if (visibilityState.current === 'showing') return;
      visibilityState.current = 'shown';
      reminders.syncToday();
      setWindowShown(true);
      setVisibilityKnown(true);
    };
    windowVisibilityGet()
      .then((shown) => {
        if (live) show(shown);
      })
      .catch(() => {
        if (live) setVisibilityKnown(true);
      });
    onWindowVisibility((shown) => {
      if (live) show(shown);
    })
      .then((unlisten) => {
        if (live) stop = unlisten;
        else unlisten();
      })
      .catch(() => {});
    const onVisibilityChange = () => {
      if (live) show(!document.hidden);
    };
    document.addEventListener('visibilitychange', onVisibilityChange);
    return () => {
      live = false;
      document.removeEventListener('visibilitychange', onVisibilityChange);
      showSequence.current += 1;
      clearShowTimer();
      stop?.();
    };
  }, [reminders, store]);

  // While started at login or closed to the tray, nothing in the hidden window draws.
  useEffect(() => {
    const root = document.documentElement;
    if (windowShown) {
      delete root.dataset.windowHidden;
      if (!wasShown.current && (document.activeElement === null || document.activeElement === document.body)) {
        focusDesk();
      }
    } else {
      root.dataset.windowHidden = 'true';
    }
    wasShown.current = windowShown;
    return () => {
      delete root.dataset.windowHidden;
    };
  }, [windowShown]);

  // Phone Snap listens only while its window is in front of the person.
  useEffect(() => {
    if (!windowShown || !desk) setSnap(false);
  }, [windowShown, desk, state.vaultPath]);

  // Opening the sound device blocks for a moment, so do it early and between animations.
  useEffect(() => {
    if (!windowShown) return;
    return listenForSound(() => store.getState().muteKnown && !store.getState().mute);
  }, [store, windowShown]);
  useEffect(() => {
    if (desk) focusDesk();
  }, [desk]);
  useEffect(() => setNames(false), [state.notice]);
  // In another folder the same number is another paper.
  useEffect(() => {
    setPreview(null);
    setOpened(null);
    setPdfStart(null);
    pdfOpener.current = null;
  }, [state.vaultPath]);
  // PDF pages belongs to the folder; a folder that goes missing leaves that screen.
  useEffect(() => {
    if (desk) return;
    setPdfStart(null);
    pdfOpener.current = null;
  }, [desk]);

  const choose = useCallback(async () => {
    const paths = await pickFiles().catch(() => null);
    if (paths === null) store.say('Ligpit couldn’t open the file picker. Drop files into this window instead.');
    else await store.add(paths);
    focusDesk();
  }, [store]);

  const search = useCallback(() => {
    // An open list of drawers would otherwise stay behind the search.
    store.openMenu(false);
    setPreview(null);
    setSearching(true);
  }, [store]);

  // A number that has just chosen from a list of drawers. Pressed again at once, it is the same
  // choice made twice, not a wish to go and look in that drawer.
  const listed = useRef({ key: '', at: 0 });
  useEffect(() => {
    const note = (event: KeyboardEvent) => {
      if (document.querySelector('[role="menu"]')) listed.current = { key: event.key, at: Date.now() };
    };
    window.addEventListener('keydown', note, true);
    return () => window.removeEventListener('keydown', note, true);
  }, []);

  useEffect(() => {
    const keys = (event: KeyboardEvent) => {
      if (pdfStart || snap) return;
      if (event.key === 'Enter' && event.repeat) {
        event.preventDefault();
        return;
      }
      if (event.defaultPrevented) return;
      const key = event.key.length === 1 ? event.key.toLowerCase() : event.key;
      const command = event.metaKey || event.ctrlKey;
      const live = store.getState();
      if (command && key === 'k') {
        event.preventDefault();
        // A code filling the screen stays in front until it is closed.
        if (live.phase === 'desk' && !document.querySelector('.qr [aria-modal="true"]')) search();
        return;
      }
      if (command && key === 'o') {
        event.preventDefault();
        if (live.phase === 'desk' && !event.repeat) void choose();
        return;
      }
      // In a field or an editable word, Cmd/Ctrl+Z stays that field's own undo.
      if (command && key === 'z' && !event.shiftKey && !event.altKey && !typing(event.target)) {
        event.preventDefault();
        // In a place, Undo belongs to that place: nothing on the hidden desk is changed.
        if (!event.repeat && !place) store.undo();
        return;
      }
      if (key === 'Escape') setDropping(false);
      if (typing(event.target) || command || event.altKey || live.phase !== 'desk') return;
      const single = onDesk(event.target);
      if (key === 'm' && single) {
        if (!event.repeat) void store.toggleMute();
        return;
      }
      // The place keys work from the desk and from every place; a layer on top keeps them.
      const to = PLACE_KEYS[key] ?? PLACES.find((option) => option.key.toLowerCase() === key)?.id;
      if (to) {
        event.preventDefault();
        if (!event.repeat && !document.querySelector('[role="dialog"]')) go(to);
        return;
      }
      // Each place has its own keys. Money and QR codes close themselves on Escape.
      if (place) {
        if (key === 'Escape' && place === 'coming') leave();
        return;
      }
      // The number on a drawer's front. A held key opens nothing twice.
      const twice = key === listed.current.key && Date.now() - listed.current.at < 1000;
      const drawer = single && /^[1-6]$/.test(key) && !twice ? SHELVES[Number(key) - 1]! : null;
      // With a drawer open, the waiting paper is left exactly as it is.
      if (opened) {
        if (key === 'Escape') backToDesk();
        // Escape still returns to where the first drawer was opened from.
        else if (drawer && drawer !== opened && !event.repeat) setOpened(drawer);
        return;
      }
      if (key === 'Escape') {
        if (live.menuOpen) store.openMenu(false);
        else if (live.view === 'desk' && store.dropUnreadDates()) store.announce('The old date is back.');
        else if (live.view === 'all') store.showDesk();
        focusDesk();
        return;
      }
      const control = event.target instanceof Element && event.target.closest('button, a');
      if ((key === 'Enter' || key === ' ') && control) return;
      // With no paper in front of you to choose a drawer for, the number opens it, as a click does.
      if (drawer && (live.view === 'all' || live.currentId === null)) {
        if (!event.repeat) openDrawer(drawer);
        return;
      }
      if (live.view !== 'desk') return;
      // In the list of waiting papers the keyboard stays in the list, on the paper moved to.
      const inList = event.target instanceof Element && !!event.target.closest('.pile-list');
      const stay = () => {
        if (!inList) focusDesk();
      };
      if ((key === 'j' && single) || key === 'ArrowDown' || key === 'ArrowRight') {
        event.preventDefault();
        store.step(1);
        stay();
      } else if ((key === 'k' && single) || key === 'ArrowUp' || key === 'ArrowLeft') {
        event.preventDefault();
        store.step(-1);
        stay();
      } else if (inList && (key === 'Home' || key === 'End')) {
        event.preventDefault();
        const papers = store.papers();
        const edge = papers[key === 'Home' ? 0 : papers.length - 1];
        if (edge) store.select(edge.id);
      } else if (single && /^[1-6]$/.test(key)) {
        store.chooseShelf(SHELVES[Number(key) - 1]!);
        stay();
      } else if (key === 'Enter') {
        event.preventDefault();
        store.file(flight);
      } else if (key === ' ') {
        event.preventDefault();
        if (live.currentId !== null) look(live.currentId);
      }
    };
    window.addEventListener('keydown', keys);
    return () => window.removeEventListener('keydown', keys);
  }, [store, search, choose, look, opened, backToDesk, openDrawer, place, go, leave, pdfStart, snap]);

  useEffect(() => {
    const front = () => void store.checkFolder(true);
    window.addEventListener('focus', front);
    return () => window.removeEventListener('focus', front);
  }, [store]);

  // A click on the desk leaves focus where it was, so Enter keeps meaning "File it".
  const hold = (event: MouseEvent) => {
    if (!(event.target as Element).closest('[data-keep-focus], .slip')) return;
    event.preventDefault();
    const active = document.activeElement;
    if (active instanceof HTMLElement && active.isContentEditable) active.blur();
  };

  const chosen = desk && !place && state.view === 'desk' ? store.current() : null;
  const knownNow = papersNow(state.notice?.known ?? [], state.files, state.filed);
  const noticeLines = state.notice
    ? (state.notice.known?.length && !knownNow.length
      ? state.notice.lines.filter((line) => !line.includes('already in your folder, so'))
      : state.notice.lines)
    : [];
  const notice = state.notice && noticeLines.length ? { ...state.notice, lines: noticeLines, known: knownNow } : null;

  if (pdfStart) return <PdfDesk core={pdfCore} start={pdfStart} onExit={closePdfPages} />;

  return (
    <div className="win" tabIndex={-1} onMouseDown={hold}>
      <TopBar
        bare={!desk}
        mute={state.mute}
        onMute={() => void store.toggleMute()}
        onSearch={search}
        onAddFiles={() => void choose()}
        onSnap={PHONE_SNAP ? (opener) => {
          snapOpener.current = opener;
          setPreview(null);
          setSearching(false);
          // Phone Snap opens over the desk, not over another place still listening behind it.
          placeOpener.current = null;
          setPlace(null);
          store.openMenu(false);
          setSnap(true);
        } : undefined}
        place={place}
        places={PLACES}
        onPlace={go}
        onOpenLink={openAboutLink}
        updates={updates}
      />
      <main className="main">
        {desk && state.adding && state.addingShown && (
          <div className="band adding">
            <div>
              <p>
                Adding {state.adding.done} of {state.adding.total} {state.adding.total === 1 ? 'file' : 'files'}…
              </p>
            </div>
          </div>
        )}
        {desk && notice && (
          <div className="band">
            <div>
              {notice.lines.map((line) => (
                <p key={line}>{line}</p>
              ))}
              <KnownPapers
                papers={notice.known ?? []}
                onShow={(paper) => {
                  // Filed since the drop: it is no longer on the desk, so it is shown where it is.
                  if (!placeOf(paper.at).waiting || !state.files.some((f) => f.id === paper.id)) return look(paper.id!);
                  setOpened(null);
                  store.showDesk();
                  store.select(paper.id!);
                  focusDesk();
                }}
              />
              {names && <p className="mono names">{notice.names.join(', ')}</p>}
            </div>
            {notice.names.length > 0 && (
              <button type="button" className="tb" aria-expanded={names} onClick={() => setNames(!names)}>
                Show names
              </button>
            )}
            <button type="button" className="tb" onClick={() => {
              store.dismissNotice();
              focusDesk();
            }}>
              Dismiss
            </button>
          </div>
        )}
        {desk && synced && state.syncKind && !state.files.length && !state.filed.length && (
          <div className="band">
            <SyncNote kind={state.syncKind} />
          </div>
        )}
        {state.phase === 'first' && (
          <FirstRun
            settingsUnreadable={state.settingsUnreadable}
            onDone={(vault) => {
              setRise(true);
              void store.open(vault).then(() => store.announce('Your desk is ready.'));
            }}
          />
        )}
        {(state.phase === 'missing' || state.phase === 'problem') && (
          <FolderProblem
            missing={state.phase === 'missing'}
            path={state.vaultPath}
            message={state.problem}
            onRetry={() => void store.retry()}
            onChoose={(path) => {
              setSynced(true);
              void store.retryFolder(path);
            }}
          />
        )}
        {desk && place === 'money' && (
          <MoneyBook onLook={look} onBack={leave} onAnnounce={store.announce} covered={searching || !!preview} revision={state.filed.length + state.touched.n} />
        )}
        {desk && place === 'coming' && <ComingUp store={reminders} onBack={leave} onLook={look} />}
        {desk && place === 'codes' && (
          <QrView
            key={qrInitial?.seq ?? 0}
            initialSha={qrInitial?.sha}
            onClose={leave}
            onAddFiles={() => {
              leave();
              void choose();
            }}
          />
        )}
        {desk && !place && opened && <ShelfView shelf={opened} store={store} count={store.drawers().find((d) => d.shelf === opened)!.count} onLook={look} onBack={backToDesk} />}
        {desk && !place && !opened && <Desk store={store} onPreview={look} onChoose={() => void choose()} onPdfPages={PDF_PAGES ? openPdfPages : undefined} visible={visibilityKnown && windowShown} />}
      </main>
      {desk && !place && (
        <>
          <div className="ledge">
            {updates && (
              <UpdateSlip
                source={updates}
                soundOn={() => store.getState().muteKnown && !store.getState().mute}
                onSeeNews={() => setNews(true)}
                visible={visibilityKnown && windowShown}
              />
            )}
            <DeskCalendar store={reminders} onOpen={() => go('coming')} visible={visibilityKnown && windowShown} />
            <FolderNotices vault={state.vaultPath} />
          </div>
          <Drawers drawers={store.drawers()} chosen={chosen?.ready ? chosen.shelf : null} opened={opened} rise={rise} onOpen={openDrawer} got={state.mark} />
        </>
      )}
      <Slip
        slip={desk && !(place && state.slip?.undo) ? state.slip : null}
        onDone={store.hideSlip}
        onUndo={() => {
          store.undo();
          focusDesk();
        }}
      />
      {desk && searching && (
        <Search
          recent={recent}
          titles={new Map(store.papers().map((paper) => [paper.id, paper.title]))}
          revision={state.touched.n}
          last={lastQuery.current}
          onQuery={(query) => (lastQuery.current = query)}
          indexing={!!state.progress && state.progress.running + state.progress.queued > 0}
          onOpen={(id, result) => {
            if (result?.path.startsWith('QR Codes/')) {
              void getFile(id)
                .then((file) => {
                  if (!file.path.startsWith('QR Codes/')) {
                    setPreview({ id, query: lastQuery.current });
                    return;
                  }
                  setSearching(false);
                  setPreview(null);
                  setOpened(null);
                  store.openMenu(false);
                  if (store.getState().slip?.undo) store.hideSlip();
                  setQrInitial({ sha: file.sha256, seq: Date.now() });
                  setPlace('codes');
                })
                .catch(() => setPreview({ id, query: lastQuery.current }));
            } else {
              setPreview({ id, query: lastQuery.current });
            }
          }}
          onClose={() => setSearching(false)}
        />
      )}
      {desk && preview && (
        <Preview
          key={preview.id}
          onChanged={store.turned}
          id={preview.id}
          withText={preview.withText}
          query={preview.query}
          onClose={() => setPreview(null)}
          onNoFolder={() => void store.checkFolder()}
          onPdfPages={PDF_PAGES ? () => openPdfPages([String(preview.id)]) : undefined}
        />
      )}
      {desk && <RemoveLayer store={store} onRemoved={() => setPreview(null)} />}
      <DropOverlay visible={dropping && desk} />
      {PHONE_SNAP && snap && desk && (
        <SnapPanel
          onClose={closeSnap}
          onArrived={() => void store.reload()}
        />
      )}
      {news && <WhatsNew backLabel="Desk" onBack={() => setNews(false)} />}
      <div className="sr" aria-live="polite">
        <span key={state.announcement.id}>{state.announcement.text}</span>
      </div>
    </div>
  );
}
