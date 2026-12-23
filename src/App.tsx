import { useCallback, useEffect, useMemo, useRef, useState, type MouseEvent } from 'react';
import { createDeskStore, useDesk, type DeskStore } from './features/desk/deskStore';
import { Drawers } from './features/desk/Drawers';
import { EmptyDesk } from './features/desk/EmptyDesk';
import { flight } from './features/desk/FilingAnimation';
import { Paper } from './features/desk/Paper';
import { stateOf } from './features/desk/paperModel';
import { listenForSound } from './features/desk/sounds';
import { Pile } from './features/desk/Pile';
import { Sentence } from './features/desk/Sentence';
import { useSize } from './features/desk/useSize';
import { WaitingGrid } from './features/desk/WaitingGrid';
import { DropOverlay } from './features/intake/DropOverlay';
import { KnownPapers, placeOf } from './features/intake/KnownPapers';
import { useHasRead } from './features/intake/useHasRead';
import { FirstRun } from './features/setup/FirstRun';
import { FolderProblem } from './features/setup/FolderProblem';
import { SyncNote } from './features/setup/SyncNote';
import { Slip } from './features/shell/Slip';
import { TopBar } from './features/shell/TopBar';
import { isMac } from './features/shell/platform';
import { ShelfView } from './features/look/ShelfView';
import { MoneyPage } from './features/money/MoneyPage';
import { QrView } from './features/qr/QrView';
import { PLACE_KEYS, type Place } from './features/shell/places';
import { Preview } from './features/look/Preview';
import { Search, type Recent } from './features/look/Search';
import { ComingUp } from './features/reminders/ComingUp';
import { DeskCalendar } from './features/reminders/DeskCalendar';
import { createRemindersStore } from './features/reminders/store';
import { capitalize, titleFromFilename } from './features/desk/format';
import { onFileDrop, onOcrProgress, openLink, pickFiles, recentFilings, SHELVES, type AboutLink, type FileView, type Shelf } from './lib/ipc';

const typing = (target: EventTarget | null) =>
  target instanceof HTMLElement && (target.isContentEditable || target.matches('input, textarea, select, [contenteditable]'));

const focusDesk = () => document.querySelector<HTMLElement>('.win')?.focus();

function recentRow(file: FileView): Recent {
  const word = file.shelf === 'Receipts' ? 'receipt' : file.shelf === 'Warranties' ? 'warranty' : file.shelf === 'Bills' ? 'bill' : '';
  const item = file.item?.trim();
  const store = file.store?.trim();
  const title = item
    ? `${capitalize(word ? `${item} ${word}` : item)}${store ? `, ${store}` : ''}`
    : titleFromFilename(file.filename);
  return { id: file.id, title, shelf: file.shelf };
}

function Desk({ store, onPreview, onChoose }: { store: DeskStore; onPreview: (id: number) => void; onChoose: () => void }) {
  const state = useDesk(store);
  const desk = useRef<HTMLDivElement>(null);
  const { height } = useSize(desk, 1200, 520);
  const papers = store.papers();
  const current = papers.find((paper) => paper.id === state.currentId) ?? null;
  const busy = state.progress ? state.progress.running + state.progress.queued : 0;
  const reading = state.progress && busy >= 2 ? { done: state.progress.completed, total: state.progress.total } : null;
  const at = papers.findIndex((paper) => paper.id === state.currentId);
  const next = papers.slice(at + 1).find((p) => stateOf(p.file, false) !== 'reading')?.file ?? null;
  const closeMenu = useCallback(() => store.openMenu(false), [store]);
  const hasRead = useHasRead(store, state.progress);
  const preparing = state.slowRead && !hasRead && isMac();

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
    <div className="desk" ref={desk}>
      <Pile papers={papers} currentId={state.currentId} reading={reading} height={height} onSelect={store.select} onSeeAll={store.showGrid} />
      <Paper paper={current} next={next} pageCount={state.pages[current.id]} onLookCloser={onPreview} preparing={preparing} queued={state.progress?.queued ?? 0} onChanged={store.turned} />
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
          focusDesk();
        }}
        onMenu={(open) => (open ? store.openMenu(true) : closeMenu())}
        onByHand={() => store.byHand(current.id)}
        onFile={() => store.file(flight)}
        onDone={focusDesk}
      />
    </div>
  );
}

export default function App() {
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
  const desk = state.phase === 'desk';

  const reminders = useMemo(createRemindersStore, []);
  // Coming Up, Money and QR codes each take the desk's place, below the same top bar.
  const [place, setPlace] = useState<Place | null>(null);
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
    store.openMenu(false);
    // A filing slip offers Undo, which would reach a desk that is out of sight.
    if (store.getState().slip?.undo) store.hideSlip();
    setPlace(next);
  }, [place, leave, store]);
  useEffect(() => {
    if (!desk) return;
    void reminders.load();
    const again = () => void reminders.load();
    window.addEventListener('focus', again);
    return () => window.removeEventListener('focus', again);
  }, [reminders, desk, state.vaultPath, state.filed, state.touched]);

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
    onFileDrop((event) => {
      if (event.type === 'enter') setDropping(true);
      else if (event.type === 'leave') setDropping(false);
      else if (event.type === 'drop') {
        setDropping(false);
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

  // Opening the sound device blocks for a moment, so do it early and between animations.
  useEffect(() => listenForSound(() => store.getState().muteKnown && !store.getState().mute), [store]);
  useEffect(() => {
    if (desk) focusDesk();
  }, [desk]);
  useEffect(() => setNames(false), [state.notice]);

  const choose = useCallback(async () => {
    const paths = await pickFiles().catch(() => null);
    if (paths === null) store.say('Ligpit couldn’t open the file picker. Drop files into this window instead.');
    else await store.add(paths);
    focusDesk();
  }, [store]);

  const search = useCallback(() => {
    setPreview(null);
    setSearching(true);
  }, []);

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
      if (key === 'm') {
        if (!event.repeat) void store.toggleMute();
        return;
      }
      // The place keys work from the desk and from every place; a layer on top keeps them.
      const to = PLACE_KEYS[key];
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
      const drawer = /^[1-6]$/.test(key) && !twice ? SHELVES[Number(key) - 1]! : null;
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
      if (key === 'j' || key === 'ArrowDown' || key === 'ArrowRight') {
        event.preventDefault();
        store.step(1);
        focusDesk();
      } else if (key === 'k' || key === 'ArrowUp' || key === 'ArrowLeft') {
        event.preventDefault();
        store.step(-1);
        focusDesk();
      } else if (/^[1-6]$/.test(key)) {
        store.chooseShelf(SHELVES[Number(key) - 1]!);
        focusDesk();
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
  }, [store, search, choose, look, opened, backToDesk, openDrawer, place, go, leave]);

  useEffect(() => {
    const front = () => void store.checkFolder();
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

  return (
    <div className="win" tabIndex={-1} onMouseDown={hold}>
      <TopBar
        bare={!desk}
        mute={state.mute}
        onMute={() => void store.toggleMute()}
        onSearch={search}
        onAddFiles={() => void choose()}
        place={place}
        onPlace={go}
        onOpenLink={openAboutLink}
      />
      <main className="main">
        {desk && state.notice && (
          <div className="band">
            <div>
              {state.notice.lines.map((line) => (
                <p key={line}>{line}</p>
              ))}
              <KnownPapers
                papers={state.notice.known ?? []}
                onShow={(paper) => {
                  if (!placeOf(paper.at).waiting) return look(paper.id!);
                  setOpened(null);
                  store.showDesk();
                  store.select(paper.id!);
                  focusDesk();
                }}
              />
              {names && <p className="mono names">{state.notice.names.join(', ')}</p>}
            </div>
            {state.notice.names.length > 0 && (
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
          <MoneyPage onLook={look} onBack={leave} onAnnounce={store.announce} covered={searching || !!preview} revision={state.filed.length + state.touched.n} />
        )}
        {desk && place === 'coming' && <ComingUp store={reminders} onBack={leave} onLook={look} />}
        {desk && place === 'codes' && (
          <QrView
            onClose={leave}
            onAddFiles={() => {
              leave();
              void choose();
            }}
          />
        )}
        {desk && !place && opened && <ShelfView shelf={opened} store={store} count={store.drawers().find((d) => d.shelf === opened)!.count} onLook={look} onBack={backToDesk} />}
        {desk && !place && !opened && <Desk store={store} onPreview={look} onChoose={() => void choose()} />}
      </main>
      {desk && !place && (
        <>
          <div className="ledge"><DeskCalendar store={reminders} onOpen={() => go('coming')} /></div>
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
          revision={state.touched.n}
          last={lastQuery.current}
          onQuery={(query) => (lastQuery.current = query)}
          indexing={!!state.progress && state.progress.running + state.progress.queued > 0}
          onOpen={(id) => setPreview({ id, query: lastQuery.current })}
          onClose={() => setSearching(false)}
        />
      )}
      {desk && preview && <Preview key={preview.id} onChanged={store.turned} id={preview.id} withText={preview.withText} query={preview.query} onClose={() => setPreview(null)} />}
      <DropOverlay visible={dropping && desk} />
      <div className="sr" aria-live="polite">
        <span key={state.announcement.id}>{state.announcement.text}</span>
      </div>
    </div>
  );
}
