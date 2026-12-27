// The Phone Snap window while it is open: it starts the server, asks it how things stand,
// and stops it when the window goes away.
import { useEffect, useRef, useState } from 'react';
import { snapReport, snapStart, snapStop, type SnapReport, type SnapStarted } from '../../lib/ipc';
import { isMac } from '../shell/platform';
import { SnapDialog } from './SnapDialog';
import type { SnapStep, SnapView } from './types';

export interface SnapServer {
  start: () => Promise<SnapStarted>;
  report: () => Promise<SnapReport>;
  stop: () => Promise<void>;
}

const REAL: SnapServer = { start: snapStart, report: snapReport, stop: snapStop };
export const ASK_EVERY_MS = 500;

// Starts and stops go to the server one after another, so a late start can never
// outlive the stop that followed it.
let turn: Promise<unknown> = Promise.resolve();
function inTurn<T>(act: () => Promise<T>): Promise<T> {
  const next = turn.then(act);
  turn = next.catch(() => {});
  return next;
}

/** The dark squares of the server's drawing of the code. */
export function modulesOf(svg: string): boolean[][] | null {
  const size = Number(/viewBox="0 0 (\d+) \1"/.exec(svg)?.[1]);
  if (!size || size > 200) return null;
  const rows = Array.from({ length: size }, () => Array<boolean>(size).fill(false));
  for (const [, x, y] of svg.matchAll(/M(\d+) (\d+)h1v1h-1z/g)) {
    const row = rows[Number(y)];
    if (row && Number(x) < size) row[Number(x)] = true;
  }
  return rows;
}

const named = (names: string[]) => names.map((name, index) => ({ id: index + 1, name }));

interface Props {
  onClose: () => void;
  /** A photo has been added, so the desk has a paper it has not seen. */
  onArrived: () => void;
  server?: SnapServer;
  mac?: boolean;
}

const STARTING: SnapView = { step: 'starting', qr: null, arrived: [] };

export function SnapPanel({ onClose, onArrived, server = REAL, mac = isMac() }: Props) {
  const [view, setView] = useState<SnapView>(STARTING);
  // Each new code and each retry is a new try.
  const [attempt, setAttempt] = useState(0);
  const arrived = useRef(onArrived);
  arrived.current = onArrived;
  const host = useRef<HTMLDivElement>(null);

  // The desk behind is out of reach while this is open.
  useEffect(() => {
    const behind = [...(host.current!.parentElement?.children ?? [])].filter((child) => child !== host.current);
    const made = behind.filter((child) => !child.hasAttribute('inert'));
    made.forEach((child) => child.setAttribute('inert', ''));
    return () => made.forEach((child) => child.removeAttribute('inert'));
  }, []);

  useEffect(() => {
    let live = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let stopped: Promise<void> | null = null;
    const stop = () => (stopped ??= inTurn(server.stop).catch(() => {}));
    // What earlier codes brought in stays listed.
    let before: string[] = [];
    let here: string[] = [];
    setView((old) => {
      before = old.arrived.map((paper) => paper.name);
      return { ...STARTING, arrived: old.arrived };
    });

    const ask = async () => {
      let report: SnapReport;
      try {
        report = await server.report();
      } catch {
        report = { active: false, paired: false, receiving: null, refused: null, names: [] };
      }
      if (!live) return;
      // An ended code no longer names what it brought, so the longest list seen is kept.
      if (report.names.length > here.length) {
        here = report.names;
        arrived.current();
      }
      const step: SnapStep = !report.active ? 'expired' : report.receiving !== null ? 'receiving' : report.paired ? 'connected' : 'waiting';
      setView((old) => ({
        step,
        qr: old.qr,
        arrived: named([...before, ...here]),
        progress: report.receiving ?? undefined,
        refused: report.active ? (report.refused ?? undefined) : undefined,
      }));
      if (report.active) timer = setTimeout(() => void ask(), ASK_EVERY_MS);
      else void stop();
    };

    inTurn(server.start).then(
      (started) => {
        if (!live) return;
        setView((old) => ({ ...old, step: 'waiting', qr: modulesOf(started.qrSvg) }));
        void ask();
      },
      (error: unknown) => {
        if (!live) return;
        const code = (error as { code?: string } | null)?.code;
        setView((old) => ({ step: code === 'noNetwork' ? 'noNetwork' : 'failed', qr: null, arrived: old.arrived }));
      },
    );
    return () => {
      live = false;
      clearTimeout(timer);
      void stop().then(() => arrived.current());
    };
  }, [attempt, server]);

  const again = () => setAttempt((n) => n + 1);

  return (
    <div ref={host} className="snap-host">
      <SnapDialog view={view} mac={mac} onClose={onClose} onNewCode={again} onRetry={again} />
    </div>
  );
}
