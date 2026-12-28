// PDF pages on the desk. The one idea: what lies on the desk is the new file, page by page,
// and each run of pages between cuts is one file.
import { useEffect, useLayoutEffect, useMemo, useReducer, useRef, useState, type CSSProperties, type KeyboardEvent, type PointerEvent } from 'react';
import { FONT_WARNING_ADVICE, FONT_WARNING_TEXT, LOSSES, REFUSALS, refusalCode, type Loss, type OpenPdf, type PdfCore, type PdfPaper, type PdfPaperState, type RefusalCode } from './core';
import { EMPTY, files, removed, step, type Sheet } from './layout';
import { Filed } from './Filed';
import { PageImage } from './PageImage';
import { breakable, unbroken } from './breaks';
import { useWindowed } from './useWindowed';
import { PlaceHead } from '../shell/PlaceHead';
import { focusIsLost } from '../shell/focus';
import { shortcut } from '../shell/platform';
import '../intake/firstRun.css';
import './pdftools.css';

interface Press { x: number; y: number; at: number; dragging: boolean }
const pagesText = (n: number) => (n === 1 ? '1 page' : `${n.toLocaleString('en')} pages`);
const papersIn = (run: Sheet[]) => new Set(run.map((s) => s.paper)).size;
const stemOf = (name: string) => name.replace(/\.pdf$/i, '');
let jobCount = 0;
const newJobId = () => `pdf-${Date.now().toString(36)}-${++jobCount}`;

export function PdfDesk({ core, start = [], onExit = () => {} }: { core: PdfCore; start?: string[]; onExit?: () => void }) {
  const [papers, setPapers] = useState<PdfPaper[]>([]);
  const [states, setStates] = useState<Record<string, PdfPaperState>>({});
  const [picked, setPicked] = useState<string[]>(start);
  const [opened, setOpened] = useState<Record<string, OpenPdf>>({});
  const [refused, setRefused] = useState<Record<string, RefusalCode>>({});
  const [layout, send] = useReducer(step, EMPTY);
  const [laid, setLaid] = useState(false);
  const [opening, setOpening] = useState(false);
  const win = useRef<HTMLDivElement>(null);
  const paperList = useRef<HTMLUListElement>(null);
  const openedIds = useRef(new Set<string>());

  // Forgets opened papers in the core too: passwords are wiped and their memory freed.
  const closeOpened = (ids = [...openedIds.current]) => {
    openedIds.current.clear();
    if (ids.length) void core.closePdfs(ids).catch(() => {});
  };

  // Opens what is not open yet. A paper that cannot be opened leaves the choice and says why.
  const open = async (ids: string[]) => {
    const answers = await Promise.allSettled(ids.map(async (id) => opened[id] ?? core.openPdf(id)));
    const good: Record<string, OpenPdf> = {};
    const bad: Record<string, RefusalCode> = {};
    answers.forEach((answer, i) => {
      if (answer.status === 'fulfilled') {
        good[ids[i]!] = answer.value;
        openedIds.current.add(ids[i]!);
      } else bad[ids[i]!] = refusalCode(answer.reason, 'pdfUnreadable');
    });
    setOpened((o) => ({ ...o, ...good }));
    setRefused(bad);
    if (Object.keys(bad).length) setPicked((now) => now.filter((id) => !(id in bad)));
    return Object.keys(bad).length ? null : ids.flatMap((id) => good[id]!.pages);
  };

  useEffect(() => () => closeOpened(), [core]); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    void core.listPdfs().then(async (list) => {
      setPapers(list);
      const ready = start.filter((id) => !list.find((p) => p.id === id)?.locked);
      if (!ready.length) return;
      const pages = await open(ready);
      if (pages && ready.length === start.length) {
        send({ type: 'open', pages });
        setLaid(true);
      }
    });
    // The starting choice is read once.
    // eslint-disable-next-line
  }, [core]);

  useLayoutEffect(() => {
    if (!laid && focusIsLost()) win.current?.focus({ preventScroll: true });
  }, [laid]);

  // Counts and lock state are read after the rows appear, only for rows on screen,
  // a small group at a time. Leaving the screen or scrolling on stops the queue.
  useEffect(() => {
    if (laid || !core.paperStates || !papers.length) return;
    const load = core.paperStates;
    const visible = new Set<string>();
    const loaded = new Set<string>();
    let stopped = false;
    let busy = false;
    const pump = async () => {
      if (stopped || busy) return;
      const batch = papers.map((p) => p.id).filter((id) => visible.has(id) && !loaded.has(id)).slice(0, 8);
      if (!batch.length) return;
      busy = true;
      try {
        const answers = await load(batch);
        if (stopped) return;
        const next: Record<string, PdfPaperState> = {};
        for (const id of batch) loaded.add(id);
        for (const answer of answers) if (batch.includes(answer.id)) next[answer.id] = answer;
        if (Object.keys(next).length) setStates((now) => ({ ...now, ...next }));
      } catch {
        for (const id of batch) loaded.add(id);
      } finally {
        busy = false;
        if (!stopped) void pump();
      }
    };
    const observer = new IntersectionObserver((entries) => {
      for (const entry of entries) {
        const id = (entry.target as HTMLElement).dataset.paper;
        if (!id) continue;
        if (entry.isIntersecting) visible.add(id);
        else visible.delete(id);
      }
      void pump();
    });
    paperList.current?.querySelectorAll<HTMLElement>('[data-paper]').forEach((row) => observer.observe(row));
    return () => { stopped = true; observer.disconnect(); };
  }, [core, laid, papers]);

  const chosen = picked.map((id) => papers.find((p) => p.id === id)).filter((p): p is PdfPaper => !!p);

  const layOut = async () => {
    setOpening(true);
    const pages = await open(picked);
    if (pages) {
      send({ type: layout.sheets.length ? 'choose' : 'open', pages });
      setLaid(true);
    }
    setOpening(false);
  };

  // A source changed under us: forget what was read and choose again.
  const again = async () => {
    closeOpened();
    setOpened({});
    setPicked([]);
    setRefused({});
    send({ type: 'open', pages: [] });
    setLaid(false);
    setStates({});
    setPapers(await core.listPdfs());
  };

  const leave = () => {
    closeOpened();
    setOpened({});
    onExit();
  };

  const backToChoose = () => {
    closeOpened();
    setOpened({});
    setLaid(false);
  };

  if (!laid) {
    const lockedOf = (p: PdfPaper) => states[p.id]?.locked ?? p.locked;
    const waiting = chosen.some((p) => lockedOf(p) && !opened[p.id]);
    return (
      <div ref={win} className="win pdf" tabIndex={-1} onKeyDown={(e) => { if (e.key === 'Escape') leave(); }}>
        <header className="top"><span className="word">Ligpit</span></header>
        <PlaceHead title="PDF pages" onBack={leave} />
        <main className="pdf-choose">
          <h2>Which papers?</h2>
          <p className="pdf-note">Choose one to split or tidy, or several to join. They are joined in the order you choose them. Your originals are never changed.</p>
          <ul className="pdf-papers" ref={paperList}>
            {papers.map((paper) => {
              const at = picked.indexOf(paper.id);
              const why = refused[paper.id];
              const state = states[paper.id];
              const locked = lockedOf(paper);
              const count = opened[paper.id]?.pages.length ?? state?.pages ?? (core.paperStates ? null : paper.pages);
              const unknown = core.paperStates && !state && paper.pages === null;
              return (
                <li key={paper.id} className={at < 0 ? '' : 'picked'}>
                  <button type="button" className="pdf-paper" data-paper={paper.id} aria-pressed={at >= 0} onClick={() => { setRefused({}); setPicked(at < 0 ? [...picked, paper.id] : picked.filter((id) => id !== paper.id)); }}>
                    <span className="pdf-thumb">
                      {locked && !opened[paper.id] ? <span className="pdf-locked">Locked</span>
                        : why === 'pdfUnreadable' ? <span className="pdf-locked">Damaged</span>
                          : opened[paper.id] ? <PageImage core={core} page={{ paper: paper.id, index: 0, damaged: false }} />
                            : <span className="pdf-plain" aria-hidden="true" />}
                    </span>
                    <span className="pdf-paper-name">{breakable(stemOf(paper.name))}</span>
                    <span className="pdf-note">{why === 'pdfUnreadable' ? 'Cannot be opened' : unknown ? '' : count ? pagesText(count) : locked ? 'Needs a password' : ''}</span>
                    {at >= 0 && <span className="pdf-order">{at + 1}</span>}
                  </button>
                  {why && <p className="pdf-refusal" role="alert">{REFUSALS[why]}</p>}
                  {locked && at >= 0 && !opened[paper.id] && <Unlock onOpen={async (password) => {
                    const answer = await core.openPdf(paper.id, password);
                    openedIds.current.add(paper.id);
                    setOpened((o) => ({ ...o, [paper.id]: answer }));
                  }} />}
                </li>
              );
            })}
          </ul>
        </main>
        <footer className="pdf-foot">
          <span role="status">{chosen.length ? `${chosen.length === 1 ? '1 paper' : `${chosen.length} papers`} chosen` : 'Nothing chosen yet'}{waiting ? '. Open the locked paper first.' : ''}</span>
          <button type="button" className="primary large" disabled={!chosen.length || waiting || opening} onClick={() => void layOut()}>{opening ? 'Opening…' : 'Lay out the pages'}</button>
        </footer>
      </div>
    );
  }

  return <Table core={core} papers={papers} opened={opened} layout={layout} send={send} onBack={backToChoose} onExit={leave} onAgain={() => void again()} />;
}

// While it is being typed in, the field holds the bare name, so the caret behaves.
function NameField({ value, onChange, disabled }: { value: string; onChange: (value: string) => void; disabled: boolean }) {
  const [typing, setTyping] = useState(false);
  return (
    <textarea
      rows={Math.max(2, Math.ceil(value.length / 18))}
      spellCheck={false}
      disabled={disabled}
      value={typing ? value : breakable(value)}
      onFocus={() => setTyping(true)}
      onBlur={() => setTyping(false)}
      onChange={(e) => onChange(unbroken(e.target.value).replace(/[\n/\\:]/g, ''))}
      onKeyDown={(e) => { e.stopPropagation(); if (e.key === 'Enter') e.preventDefault(); }}
    />
  );
}

function Unlock({ onOpen }: { onOpen: (password: string) => Promise<void> }) {
  const [password, setPassword] = useState('');
  const [wrong, setWrong] = useState<string | null>(null);
  // It opens under the card, which may be at the foot of the window: bring all of it into view.
  const form = useRef<HTMLFormElement>(null);
  useEffect(() => {
    form.current?.scrollIntoView?.({ block: 'nearest' });
  }, [wrong]);
  return (
    <form ref={form} className="pdf-unlock" onSubmit={(e) => { e.preventDefault(); onOpen(password).catch((error: unknown) => setWrong(REFUSALS[refusalCode(error, 'pdfUnreadable')])); }}>
      <label>
        Password for this PDF
        <input type="password" autoFocus value={password} onChange={(e) => { setPassword(e.target.value); setWrong(null); }} onKeyDown={(e) => { if (e.key !== 'Escape') e.stopPropagation(); }} />
      </label>
      <button type="submit" className="secondary">Open</button>
      <p role="status">{wrong ?? 'Not saved. A new file made from it will have no password.'}</p>
    </form>
  );
}

interface TableProps {
  core: PdfCore;
  papers: PdfPaper[];
  opened: Record<string, OpenPdf>;
  layout: typeof EMPTY;
  send: (s: Parameters<typeof step>[1]) => void;
  onBack: () => void;
  onExit: () => void;
  onAgain: () => void;
}

function Table({ core, papers, opened, layout, send, onBack, onExit, onAgain }: TableProps) {
  const { sheets } = layout;
  const [focus, setFocus] = useState(0);
  const [anchor, setAnchor] = useState(0);
  const [names, setNames] = useState<Record<string, string>>({});
  const [saved, setSaved] = useState<{ jobId: string; names: string[] } | null>(null);
  const [saving, setSaving] = useState<{ done: number; total: number } | null>(null);
  const [warning, setWarning] = useState<{ jobId: string; total: number } | null>(null);
  const [undoing, setUndoing] = useState(false);
  const [undoTrouble, setUndoTrouble] = useState<RefusalCode | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [trouble, setTrouble] = useState<RefusalCode | null>(null);
  const job = useRef<AbortController | null>(null);
  const waiting = useRef<string | null>(null);
  const slip = useRef<HTMLElement>(null);
  const busy = saving !== null || warning !== null || undoing;
  const [drag, setDrag] = useState<{ place: number | null; x: number; y: number } | null>(null);
  const drop = drag?.place ?? null;
  const desk = useRef<HTMLDivElement>(null);
  const press = useRef<Press | null>(null);
  const moved = useRef(false);
  const refocus = useRef(false);

  const at = Math.min(focus, sheets.length - 1);
  const [from, to] = [Math.min(at, anchor, sheets.length - 1), Math.min(Math.max(at, anchor), sheets.length - 1)];
  const selected = useMemo(() => sheets.slice(from, to + 1).map((s) => s.key), [sheets, from, to]);
  const runs = files(sheets);
  const gone = useMemo(() => removed(layout), [layout]);
  const top = gone.at(-1);
  const pile = useRef<HTMLButtonElement>(null);
  const used = [...new Set(sheets.map((s) => s.paper))];
  const folder = papers.find((p) => p.id === sheets[0]?.paper)?.folder ?? '';
  const paperName = (id: string) => stemOf(papers.find((p) => p.id === id)!.name);
  const suggested = (run: Sheet[], i: number) =>
    runs.length > 1 ? `${paperName(run[0]!.paper)}_part-${i + 1}` : `${paperName(run[0]!.paper)}_${used.length > 1 ? 'joined' : 'copy'}`;
  const nameOf = (run: Sheet[], i: number) => names[run[0]!.key] ?? suggested(run, i);
  const damaged = sheets.findIndex((s) => s.damaged);
  const losses = (Object.keys(LOSSES) as Loss[]).filter((loss) => used.some((id) => opened[id]?.losses.includes(loss)));
  const refusedContent = trouble === 'removedContentRemains';
  const canSave = typeof core.savePdfs === 'function';
  const one = sheets.length === 1 && !gone.length;
  // A few pages are drawn large. Split into files, the files share the height.
  const few = sheets.length <= 3;
  const win = useRef<HTMLDivElement>(null);
  const runStarts = useMemo(() => files(sheets).reduce<number[]>((all, _run, i, list) => [...all, i ? all[i - 1]! + list[i - 1]!.length : 0], []), [sheets]);
  const view = useWindowed(desk, runs, runStarts);

  const go = (index: number, extend = false) => {
    const next = Math.max(0, Math.min(index, sheets.length - 1));
    setFocus(next);
    if (!extend) setAnchor(next);
    view.reveal(next);
    refocus.current = true;
  };
  useEffect(() => {
    if (!refocus.current) return;
    refocus.current = false;
    const el = desk.current?.querySelector<HTMLElement>(`[data-at="${at}"]`);
    el?.focus({ preventScroll: view.windowed });
    if (!view.windowed) el?.scrollIntoView?.({ block: 'nearest' });
  });
  // A page that scrolls out of view takes the keyboard with it; the screen keeps it.
  useEffect(() => {
    if (!refocus.current && focusIsLost()) win.current?.focus({ preventScroll: true });
  });
  useLayoutEffect(() => {
    desk.current?.querySelector<HTMLElement>('[data-at="0"]')?.focus({ preventScroll: true });
  }, []);
  useEffect(() => {
    if (trouble || warning) slip.current?.querySelector<HTMLElement>('.pdf-refused, .pdf-act .primary, .pdf-act button')?.focus();
  }, [trouble, warning]);
  useEffect(() => {
    if (undoTrouble) slip.current?.querySelector<HTMLElement>('.pdf-done button')?.focus();
  }, [undoTrouble]);
  useEffect(() => {
    setSaved(null);
    setTrouble(null);
    setUndoTrouble(null);
    setNotice(null);
  }, [sheets]);
  const stopWaiting = () => {
    const jobId = waiting.current;
    if (!jobId) return;
    waiting.current = null;
    void core.cancelPdfSave?.(jobId).catch(() => undefined);
  };
  // Leaving the screen stops a save that is still running or waiting at a font warning.
  useEffect(() => () => {
    job.current?.abort();
    stopWaiting();
  }, []); // eslint-disable-line react-hooks/exhaustive-deps
  // Save and Cancel replace each other, so the focus follows.
  const was = useRef(false);
  useEffect(() => {
    if (busy === was.current) return;
    was.current = busy;
    slip.current?.querySelector<HTMLElement>(busy ? '.pdf-cancel' : '.pdf-done, .primary')?.focus();
  }, [busy]);

  // The selection stays on the pages that moved.
  const move = (index: number) => {
    const next = Math.max(0, Math.min(index, sheets.length - selected.length));
    send({ type: 'move', keys: selected, to: next });
    setFocus(next + (at - from));
    setAnchor(next + (anchor - from));
    view.reveal(next + (at - from));
    refocus.current = true;
  };
  const turn = (by: 90 | -90) => send({ type: 'turn', keys: selected, by });
  // A copy of the page goes to the pile. The desk has already moved on.
  const toPile = () => {
    const page = desk.current?.querySelector<HTMLElement>(`[data-at="${from}"] .pdf-page`);
    const end = pile.current?.getBoundingClientRect();
    if (!page || !end || typeof page.animate !== 'function' || window.matchMedia('(prefers-reduced-motion: reduce)').matches) return;
    const source = page.querySelector('canvas');
    // The box of the drawn page, which is already turned: the copy is drawn turned to match.
    const box = (source ?? page).getBoundingClientRect();
    const ghost = document.createElement('canvas');
    const turned = sheets[from]!.turn;
    const sideways = turned === 90 || turned === 270;
    const [w, h] = [source?.width ?? 240, source?.height ?? 340];
    ghost.width = sideways ? h : w;
    ghost.height = sideways ? w : h;
    const pen = source && ghost.getContext('2d');
    if (pen) {
      pen.translate(ghost.width / 2, ghost.height / 2);
      pen.rotate((turned * Math.PI) / 180);
      pen.drawImage(source, -w / 2, -h / 2);
    }
    ghost.className = 'pdf-ghost';
    ghost.setAttribute('aria-hidden', 'true');
    Object.assign(ghost.style, { left: `${box.left}px`, top: `${box.top}px`, width: `${box.width}px`, height: `${box.height}px` });
    document.body.appendChild(ghost);
    const move = `translate(${end.left - box.left}px, ${end.top - box.top}px) scale(${24 / box.width}) rotate(8deg)`;
    ghost.animate([{ transform: 'none' }, { transform: move }], { duration: 260, easing: 'cubic-bezier(.45,0,.2,1)' }).onfinish = () => ghost.remove();
  };
  const remove = () => {
    if (selected.length >= sheets.length) return send({ type: 'remove', keys: selected });
    toPile();
    send({ type: 'remove', keys: selected });
    go(from);
  };
  const cut = () => send({ type: 'cut', key: sheets[from]!.key });

  const columns = () => {
    if (view.windowed) return view.cols;
    const tiles = [...(desk.current?.querySelector(`[data-at="${at}"]`)?.closest('ol')?.children ?? [])] as HTMLElement[];
    return tiles.filter((t) => t.offsetTop === tiles[0]!.offsetTop).length || 1;
  };

  const keys = (e: KeyboardEvent) => {
    if (e.key === 'Escape') {
      e.preventDefault();
      if (warning) void cancelWarning();
      else if (busy) job.current?.abort();
      else if (drag) dragStop();
      else if (refusedContent) { setTrouble(null); go(at); }
      else onBack();
      return;
    }
    if (busy || refusedContent || (e.target as HTMLElement).tagName === 'INPUT') return;
    const k = e.key.toLowerCase();
    const command = e.metaKey || e.ctrlKey;
    if (command && k === 'z') { e.preventDefault(); send({ type: e.shiftKey ? 'redo' : 'undo' }); refocus.current = true; return; }
    if (command || (e.target !== e.currentTarget && !(e.target as HTMLElement).closest('.pdf-sheet'))) return;
    const by = { arrowleft: -1, arrowright: 1, arrowup: -columns(), arrowdown: columns() }[k];
    if (by !== undefined) {
      e.preventDefault();
      if (e.altKey) move(from + by);
      else go(at + by, e.shiftKey);
    } else if (k === 'home' || k === 'end') {
      e.preventDefault();
      // With Option or Alt the chosen pages go there; without it only the choice does.
      if (e.altKey) move(k === 'home' ? 0 : sheets.length);
      else go(k === 'home' ? 0 : sheets.length - 1, e.shiftKey);
    }
    else if (k === 'r') turn(e.shiftKey ? -90 : 90);
    else if (k === 'delete' || k === 'backspace') { e.preventDefault(); remove(); }
    else if (k === 's') { cut(); refocus.current = true; }
  };

  // Pointer events, not the browser's drag and drop, which the desktop window takes for files.
  // The landing place is the page nearest the pointer, so gaps and the edges count too.
  const target = (x: number, y: number) => {
    const view = desk.current!.getBoundingClientRect();
    const px = Math.max(view.left + 1, Math.min(x, view.right - 1));
    const py = Math.max(view.top + 1, Math.min(y, view.bottom - 1));
    let best: number | null = null;
    let least = Infinity;
    for (const tile of desk.current!.querySelectorAll<HTMLElement>('[data-at]')) {
      const box = tile.getBoundingClientRect();
      // Another row is always further than any page in this one.
      const off = Math.max(box.top - py, 0, py - box.bottom) * 1000 + Math.abs(px - (box.left + box.width / 2));
      if (off < least) {
        least = off;
        best = Number(tile.dataset.at) + (px > box.left + box.width / 2 ? 1 : 0);
      }
    }
    return best;
  };
  // Where the first moving page will be once the moving ones are lifted out.
  const landing = (place: number) => place - Math.max(0, Math.min(place - from, selected.length));
  const show = (p: Press) => setDrag({ place: target(p.x, p.y), x: p.x, y: p.y });
  const dragMove = (e: PointerEvent) => {
    const p = press.current;
    if (busy || !p || (!p.dragging && Math.hypot(e.clientX - p.x, e.clientY - p.y) < 6)) return;
    // The desk holds the pointer, not the page, which may be taken off screen while dragging.
    if (!p.dragging) desk.current?.setPointerCapture?.(e.pointerId);
    Object.assign(p, { x: e.clientX, y: e.clientY });
    if (!p.dragging) {
      p.dragging = true;
      if (p.at < from || p.at > to) { setFocus(p.at); setAnchor(p.at); }
    }
    show(p);
  };
  const dragging = drag !== null;
  // Held near the top or bottom edge, the desk scrolls, faster the nearer the edge.
  useEffect(() => {
    if (!dragging) return;
    let held = 0;
    let frame = requestAnimationFrame(function tick() {
      const view = desk.current!;
      const box = view.getBoundingClientRect();
      const p = press.current;
      if (p) {
        const near = 64;
        const by = p.y > box.bottom - near ? Math.min(near, p.y - box.bottom + near) : p.y < box.top + near ? -Math.min(near, box.top + near - p.y) : 0;
        const before = view.scrollTop;
        // The longer it is held there the faster it goes, so page 2,000 is a few seconds away.
        held = by ? held + 1 : 0;
        view.scrollTop += Math.round((by / 4) * Math.min(12, 1 + held / 20));
        if (view.scrollTop !== before) show(p);
      }
      frame = requestAnimationFrame(tick);
    });
    return () => cancelAnimationFrame(frame);
  }, [dragging]);
  const dragStop = () => {
    press.current = null;
    setDrag(null);
  };
  const dragEnd = (e: PointerEvent) => {
    const p = press.current;
    dragStop();
    if (!p?.dragging) return;
    moved.current = true;
    const place = target(e.clientX, e.clientY);
    if (place !== null) move(landing(place));
  };

  const save = async () => {
    const savePdfs = core.savePdfs;
    if (!savePdfs || job.current) return;
    const mine = (job.current = new AbortController());
    const id = newJobId();
    setTrouble(null);
    setUndoTrouble(null);
    setNotice(null);
    setSaved(null);
    setSaving({ done: 0, total: sheets.length });
    try {
      setSaved({
        jobId: id,
        names: await savePdfs(
          runs.map((run, i) => ({ name: nameOf(run, i), folder, pages: run.map(({ paper, index, turn }) => ({ paper, index, turn })) })),
          { id, signal: mine.signal, progress: (done, total) => setSaving({ done, total }) },
        ),
      });
    } catch (error) {
      if (mine.signal.aborted) setTrouble('cancelled');
      else {
        const code = refusalCode(error, 'saveFailed');
        if (code === 'needsFontWarning') {
          waiting.current = id;
          setWarning({ jobId: id, total: sheets.length });
        } else setTrouble(code);
      }
    }
    job.current = null;
    setSaving(null);
  };

  const saveAnyway = async () => {
    const place = core.placePdfSave;
    if (!place || !warning || job.current) return;
    const pending = warning;
    waiting.current = null;
    const mine = (job.current = new AbortController());
    const stop = () => { void core.cancelPdfSave?.(pending.jobId).catch(() => undefined); };
    mine.signal.addEventListener('abort', stop, { once: true });
    setWarning(null);
    setTrouble(null);
    setNotice(null);
    setSaving({ done: pending.total, total: pending.total });
    try {
      const names = await place(pending.jobId);
      if (mine.signal.aborted) setTrouble('cancelled');
      else setSaved({ jobId: pending.jobId, names });
    } catch (error) {
      setTrouble(mine.signal.aborted ? 'cancelled' : refusalCode(error, 'saveFailed'));
    }
    mine.signal.removeEventListener('abort', stop);
    job.current = null;
    setSaving(null);
  };

  const cancelWarning = async () => {
    if (!warning) return;
    const { jobId } = warning;
    waiting.current = null;
    try { await core.cancelPdfSave?.(jobId); } catch { /* The warning still closes. */ }
    setWarning(null);
    setTrouble('cancelled');
  };

  const undo = async () => {
    const undoPdfSave = core.undoPdfSave;
    if (!undoPdfSave || !saved || undoing) return;
    setUndoing(true);
    setUndoTrouble(null);
    try {
      await undoPdfSave(saved.jobId);
      const count = saved.names.length;
      setSaved(null);
      setNotice(count === 1 ? 'Undone. 1 new file is no longer in your folder.' : `Undone. ${count} new files are no longer in your folder.`);
    } catch (error) {
      setUndoTrouble(refusalCode(error, 'undoUnavailable'));
    }
    setUndoing(false);
  };
  // A file from the Inbox stays on the desk; it has no drawer.
  const onDesk = folder.split('/')[0] === 'Inbox';
  const originals = used.length > 1 ? 'Your originals have not changed.' : 'Your original has not changed.';
  const apart = gone.length > 0 || runs.length > 1;

  return (
    <div ref={win} className="win pdf" tabIndex={-1} onKeyDown={keys}>
      <header className="top"><span className="word">Ligpit</span></header>
      <PlaceHead
        title="PDF pages"
        onBack={() => { stopWaiting(); onExit(); }}
        actions={<>
          <button type="button" className="tb" disabled={busy} onClick={onBack}>Choose other papers</button>
          <button type="button" className="tb" disabled={busy || !layout.past.length} onClick={() => send({ type: 'undo' })}>Undo <kbd>{shortcut('Z')}</kbd></button>
          <button type="button" className="tb" disabled={busy || !layout.future.length} onClick={() => send({ type: 'redo' })}>Redo</button>
        </>}
      />
      <div className="pdf-body">
        <div className="pdf-left">
          <div
            className={`pdf-table${sheets.length > 40 ? ' many' : ''}${few ? ' few' : ''}${view.windowed ? ' windowed' : ''}`}
            ref={desk}
            style={few ? ({ '--most': Math.max(...runs.map((run) => run.length)), '--files': runs.length } as CSSProperties) : undefined}
            onScroll={view.onScroll}
            onPointerMove={dragMove}
            onPointerUp={dragEnd}
            onPointerCancel={dragStop}
          >
            {runs.map((run, i) => (
              <section key={run[0]!.key} className={`${i > 0 ? 'torn-above' : ''}${i < runs.length - 1 ? ' torn-below' : ''}`} aria-label={`New file ${i + 1}, ${pagesText(run.length)}`}>
                <h2>{runs.length > 1 ? `New file ${i + 1}` : 'The new file'} <span className="pdf-note">{pagesText(run.length)}{papersIn(run) > 1 ? `, ${papersIn(run)} papers stapled` : ''}</span></h2>
                <ol data-run={i} style={view.pad(i)}>
                  {view.slice(i).map((sheet, k) => {
                    const n = runStarts[i]! + view.first(i) + k;
                    const where = `Page ${n + 1} of ${sheets.length}, from ${paperName(sheet.paper)} page ${sheet.index + 1}${sheet.turn ? `, turned ${sheet.turn} degrees` : ''}${sheet.damaged ? ', damaged' : ''}`;
                    return (
                      <li key={sheet.key} className={drop === n ? 'drop-before' : drop === n + 1 && n === sheets.length - 1 ? 'drop-after' : ''}>
                        <button
                          type="button"
                          className={`pdf-sheet${n >= from && n <= to ? ' on' : ''}${sheet.damaged ? ' damaged' : ''}`}
                          data-at={n}
                          tabIndex={n === (view.shows(at) ? at : view.firstShown) ? 0 : -1}
                          aria-pressed={n >= from && n <= to}
                          aria-label={where}
                          onClick={(e) => { if (moved.current) moved.current = false; else go(n, e.shiftKey); }}
                          onPointerDown={(e) => { moved.current = false; press.current = { x: e.clientX, y: e.clientY, at: n, dragging: false }; }}
                        >
                          {sheet === run[0] && papersIn(run) > 1 && <span className="pdf-staple" aria-hidden="true" />}
                          <span className={`pdf-page t${sheet.turn}`}>
                            {sheet.damaged ? <span className="pdf-torn">Damaged<br />page</span> : <PageImage core={core} page={sheet} maxPx={few ? 680 : 340} />}
                          </span>
                          <span className="pdf-num mono">{n + 1}</span>
                        </button>
                      </li>
                    );
                  })}
                </ol>
              </section>
            ))}
          </div>
          <div className="pdf-hand" role="group" aria-label="Chosen pages">
            <strong>{from === to ? `Page ${(from + 1).toLocaleString('en')}` : `Pages ${(from + 1).toLocaleString('en')} to ${(to + 1).toLocaleString('en')}`}</strong>
            {!one && <>
              <button type="button" className="secondary" disabled={busy || from === 0} onClick={() => move(from - 1)}>Move back</button>
              <button type="button" className="secondary" disabled={busy || to === sheets.length - 1} onClick={() => move(from + 1)}>Move on</button>
            </>}
            <button type="button" className="secondary" disabled={busy} onClick={() => turn(-90)}>Turn left</button>
            <button type="button" className="secondary" disabled={busy} onClick={() => turn(90)}>Turn right <kbd>R</kbd></button>
            {!one && <>
              <button type="button" className="secondary" disabled={busy || selected.length === sheets.length} onClick={remove}>Remove <kbd>Del</kbd></button>
              <button type="button" className="secondary" disabled={busy || from === 0} onClick={cut}>{sheets[from]?.cut ? 'Join to file above' : 'Split here'} <kbd>S</kbd></button>
            </>}
          </div>
          <div className="pdf-under">
            <p className="pdf-keys">{one ? (canSave ? 'This PDF has one page. You can turn it and save a copy.' : 'This PDF has one page. You can turn it.') : <>Arrows choose a page, Shift chooses more. {shortcut('Z').includes('⌘') ? 'Option' : 'Alt'} with an arrow, Home or End moves it, or drag.</>}</p>
            {!one && <button ref={pile} type="button" className={`pdf-pile${top ? '' : ' empty'}`} disabled={busy || !top} onClick={() => top && send({ type: 'restore', key: top.key })}>
              <span className="pdf-stack" aria-hidden="true">{top && <PageImage key={top.key} core={core} page={top} />}</span>
              <span>{top ? <><strong>Put back</strong><br />{' '}{gone.length} removed</> : 'Removed pages'}</span>
            </button>}
          </div>
        </div>
        <aside ref={slip} className="pdf-slip" aria-label="What will be saved">
          {refusedContent ? (
            <div className="pdf-refused" role="alert" tabIndex={-1}>
              <h2>Nothing was saved</h2>
              <p>{REFUSALS.removedContentRemains}</p>
              <p><strong>{originals}</strong></p>
              <h3>What you can do</h3>
              {apart && (
                <>
                  <section className="pdf-way">
                    <h4>In Ligpit</h4>
                    <p>Keep the pages together in one file.</p>
                    <button type="button" className="primary" onClick={() => { send({ type: 'whole' }); setTrouble(null); refocus.current = true; }}>Put the pages back together</button>
                  </section>
                  <p className="pdf-or">or</p>
                </>
              )}
              <section className="pdf-way other">
                <h4>Make the smaller file yourself</h4>
                <ol>
                  <li>Open {used.length > 1 ? 'each original' : 'the original'} in your usual PDF reader.</li>
                  <li>Print only the pages you want.</li>
                  <li>Choose to save as PDF.</li>
                </ol>
              </section>
              <button type="button" className="secondary" onClick={() => { setTrouble(null); refocus.current = true; }}>Back to the pages <kbd>Esc</kbd></button>
            </div>
          ) : warning ? (
            <div className="pdf-refused" role="alert" tabIndex={-1}>
              <h2>{REFUSALS.needsFontWarning}</h2>
              <p>{FONT_WARNING_TEXT}</p>
              <p><strong>{FONT_WARNING_ADVICE}</strong></p>
              <p>{originals}</p>
              {/* Two of the same button: neither answer is pushed. */}
              <div className="pdf-even">
                <button type="button" className="secondary" onClick={() => void cancelWarning()}>Cancel</button>
                <button type="button" className="secondary" disabled={typeof core.placePdfSave !== 'function'} onClick={() => void saveAnyway()}>Save anyway</button>
              </div>
            </div>
          ) : (
            <>
              <h2>{runs.length > 1 ? `${runs.length} new files` : 'One new file'}</h2>
              {losses.length > 0 && !saved && (
                <div className="pdf-losses">
                  <h3>What the new {runs.length > 1 ? 'files' : 'file'} will not have</h3>
                  <ul>{losses.map((loss) => <li key={loss}>{LOSSES[loss]}</li>)}</ul>
                </div>
              )}
              {!saved && (
                <>
                <div className="pdf-names">
                  {runs.map((run, i) => (
                    <label key={run[0]!.key}>
                      <span>{runs.length > 1 ? `Name of file ${i + 1}` : 'Name'} · {pagesText(run.length)}</span>
                      <span className="pdf-name">
                        <NameField disabled={busy} value={nameOf(run, i)} onChange={(value) => { setNames({ ...names, [run[0]!.key]: value }); setNotice(null); }} />
                        <span className="mono">.pdf</span>
                      </span>
                    </label>
                  ))}
                </div>
                <p><span className="pdf-note">Saved in</span><br /><span className="mono">{folder}</span></p>
                <p className="pdf-promise">{used.length > 1 ? 'Your originals are not changed.' : 'Your original is not changed.'}{canSave ? ' A name already in use gets a number.' : ''}</p>
                {canSave && apart && <p className="pdf-note">Before saving, Ligpit checks that the pages you left out are not inside the new {runs.length > 1 ? 'files' : 'file'}.</p>}
                </>
              )}
              {damaged >= 0 && (
                <p className="pdf-warn">Page {damaged + 1} is damaged{canSave ? ' and cannot be copied. Remove it to save.' : '.'}{' '}
                  <button type="button" onClick={() => go(damaged)}>Show it</button>
                </p>
              )}
              {saved ? (
                <>
                  <div className="pdf-done" role="status" tabIndex={-1}>
                    <Filed core={core} page={sheets[0]!} shelf={folder.split('/')[0]!} drawer={!onDesk} />
                    <p>Saved {saved.names.length === 1 ? 'the new file' : `${saved.names.length} new files`} {onDesk ? 'on your desk' : `in ${folder}`}</p>
                    {saved.names.map((name) => <p key={name} className="mono">{breakable(name)}</p>)}
                    <p className="pdf-note">{originals}</p>
                    <div className="pdf-next">
                      {core.undoPdfSave && (
                        <button type="button" className="secondary" disabled={undoing} onClick={() => void undo()}>
                          {undoing ? 'Undoing…' : 'Undo'}
                        </button>
                      )}
                      <button type="button" className="primary" disabled={undoing} onClick={onExit}>Done</button>
                    </div>
                  </div>
                  {undoTrouble && <p className="pdf-warn" role="alert">{REFUSALS[undoTrouble]}</p>}
                </>
              ) : canSave ? (
                <div className="pdf-act">
                  {notice && !trouble && <p role="status">{notice}</p>}
                  {trouble && <p className="pdf-warn" role="alert">{REFUSALS[trouble]}</p>}
                  {saving ? (
                    <>
                      <p role="status">{saving.done < saving.total ? 'Saving…' : 'Checking the new file…'}</p>
                      <progress aria-label="Pages copied" value={saving.done} max={saving.total} />
                      <span className="pdf-note">{saving.done.toLocaleString('en')} of {pagesText(saving.total)}</span>
                      <button type="button" className="secondary pdf-cancel" onClick={() => job.current?.abort()}>Cancel <kbd>Esc</kbd></button>
                    </>
                  ) : trouble === 'fileMoved' ? (
                    <button type="button" className="primary large" onClick={onAgain}>Choose the papers again</button>
                  ) : (
                    <button type="button" className="primary large" disabled={damaged >= 0 || runs.some((run, i) => !nameOf(run, i).trim())} onClick={() => void save()}>
                      {runs.length > 1 ? `Save ${runs.length} new files` : 'Save as a new file'}
                    </button>
                  )}
                </div>
              ) : null}
            </>
          )}
        </aside>
      </div>
      {drag && drop !== null && (
        <span className="pdf-lands" aria-hidden="true" style={{ left: drag.x + 14, top: Math.min(drag.y + 14, window.innerHeight - 44) }}>
          {selected.length > 1 ? `${selected.length} pages land` : 'Lands'} as page {landing(drop) + 1}
        </span>
      )}
      <p className="sr" role="status">{layout.said}</p>
    </div>
  );
}
