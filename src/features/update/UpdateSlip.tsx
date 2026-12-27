// A small slip of paper standing on the cabinet, beside the day calendar. It takes its own
// room in the ledge, so it never lies over the paper, the pile or anything else.
import { useEffect, useRef, useState, useSyncExternalStore, type KeyboardEvent, type ReactNode } from 'react';
import { formatDate } from '../desk/format';
import { playSound } from '../desk/sounds';
import { isMac } from '../shell/platform';
import type { Failure, UpdatePhase, UpdateSource, UpdateState } from './state';
import './update.css';

export function useUpdate(source: UpdateSource): UpdateState {
  return useSyncExternalStore(source.subscribe, source.getState);
}

const mb = (bytes: number) => Math.round(bytes / 1_000_000);
export const amount = (received: number, total: number | null) =>
  total ? `${mb(received)} of ${mb(total)} MB` : `${mb(received)} MB so far`;

function failureWords(why: Failure, version: string, windows: boolean): { title: string; line: string; act?: string } {
  switch (why) {
    case 'offline':
      return { title: 'Couldn’t reach GitHub', line: `Ligpit ${version} was not downloaded.`, act: 'Try again' };
    case 'stopped':
      return { title: 'The download stopped half way', line: 'Start it again when you like.', act: 'Try again' };
    case 'badFile':
      return { title: 'The file did not pass its check', line: 'Ligpit threw it away.', act: 'Download again' };
    case 'diskFull':
      return { title: 'The disk is full', line: 'Free some space first.', act: 'Try again' };
    case 'storage':
      return { title: 'Ligpit couldn’t save the update', line: 'Check its folder and try again.', act: 'Try again' };
    case 'installFailed':
      return { title: 'Ligpit couldn’t install the update', line: 'Ligpit is still working with your papers.', act: 'Try again' };
    case 'unfinished':
      return { title: 'The update didn’t finish', line: 'Ligpit is still working with your papers.', act: 'Try again' };
    case 'openFailed':
      return { title: 'Ligpit was updated, but couldn’t open itself again', line: 'Close Ligpit and open it again.' };
    case 'noUpdate':
      return { title: 'There is no update to get', line: 'You have the newest version.', act: 'Look again' };
    case 'cannotReplace':
      return {
        title: 'Ligpit can’t replace itself here',
        line: windows ? `Get ${version} from the download page.` : 'It is not in Applications.',
        act: 'Open the download page',
      };
  }
}

/** Said aloud when the slip changes. Progress is left to the bar, which is read on request. */
function spoken(phase: UpdatePhase, windows: boolean): string {
  switch (phase.kind) {
    case 'idle':
      return '';
    case 'ask':
      return 'Check for new versions? Once a day, Ligpit asks GitHub if there is a newer one. It sends nothing about your papers.';
    case 'available':
      return phase.aside ? 'Update put aside.' : `Ligpit ${phase.version} is ready.`;
    case 'downloading':
      return `Downloading Ligpit ${phase.version}.`;
    case 'ready':
      if (phase.choice === 'nextOpen') return `Ligpit ${phase.version} will be put in when you next open it.`;
      if (phase.choice === 'restart') return windows ? 'Ligpit closes and updates when your papers are done.' : 'Ligpit restarts when your papers are done.';
      return `Ligpit ${phase.version} is downloaded.`;
    case 'done':
      return `Updated to Ligpit ${phase.version}.`;
    case 'failed': {
      if (phase.aside) return phase.why === 'openFailed' ? '' : 'Update put aside.';
      const words = failureWords(phase.why, phase.version, windows);
      // An installer that stopped half way may have changed files, so no promise there.
      if (phase.why === 'openFailed' || phase.why === 'unfinished') return `${words.title}. ${words.line}`;
      return `${words.title}. ${words.line} Nothing on your computer has changed.`;
    }
  }
}

interface Props {
  source: UpdateSource;
  /** Opens What's new for that version. */
  onSeeNews: (version: string) => void;
  /** Whether sound is on. The stamp uses the filing sound and follows the same switch. */
  soundOn?: () => boolean;
  windows?: boolean;
  /** False while the window is hidden at login or closed to the tray. */
  visible?: boolean;
}

export function UpdateSlip({ source, onSeeNews, soundOn = () => false, windows = !isMac(), visible = true }: Props) {
  const { phase, papersBusy } = useUpdate(source);
  const root = useRef<HTMLElement>(null);
  const held = useRef(false);
  const [said, setSaid] = useState('');

  const words = spoken(phase, windows);
  useEffect(() => setSaid(words), [words]);

  // A pressed button often leaves with its slip. The keyboard goes to what took its place.
  const shape = `${phase.kind}/${'aside' in phase ? phase.aside : ''}/${'choice' in phase ? phase.choice : ''}`;
  useEffect(() => {
    if (!held.current || (document.activeElement && document.activeElement !== document.body)) return;
    const first = root.current?.querySelector<HTMLElement>('button');
    if (first) first.focus();
    else {
      held.current = false;
      document.querySelector<HTMLElement>('.win')?.focus();
    }
  }, [shape]);

  if (!visible) return null;

  const act = (type: 'download' | 'stop' | 'later' | 'show' | 'restart' | 'onNextOpen' | 'openDownloadPage') => () => source.send({ type });
  const keys = (event: KeyboardEvent) => {
    if (event.key !== 'Escape') return;
    // Escape on the question is "No thanks"; on anything else it puts the slip aside.
    if (phase.kind === 'ask') source.send({ type: 'answer', yes: false });
    else if ((phase.kind === 'available' || phase.kind === 'failed') && !phase.aside) source.send({ type: 'later' });
    else return;
    event.stopPropagation();
    event.preventDefault();
  };

  const slip = (kind: string, children: ReactNode) => (
    <section
      ref={root}
      className={`upd upd-${kind}`}
      aria-label="Ligpit update"
      data-keep-focus
      onKeyDown={keys}
      onFocus={() => (held.current = true)}
      onBlur={(event) => {
        if (event.relatedTarget && !event.currentTarget.contains(event.relatedTarget)) held.current = false;
      }}
    >
      {children}
    </section>
  );
  const small = (label: string, name: string) =>
    slip(
      'aside',
      <button type="button" className="upd-tag" aria-label={name} onClick={act('show')}>
        {label}
      </button>,
    );

  let view: ReactNode = null;
  if (phase.kind === 'ask') {
    view = slip(
      'ask',
      <div className="upd-paper">
        <div className="upd-words">
          <h2>Check for new versions?</h2>
          <p>Once a day, Ligpit asks GitHub if there is a newer one. It sends nothing about your papers.</p>
        </div>
        <div className="upd-acts">
          <button type="button" className="secondary" onClick={() => source.send({ type: 'answer', yes: true })}>Yes, check</button>
          <button type="button" className="secondary" onClick={() => source.send({ type: 'answer', yes: false })}>No thanks</button>
        </div>
      </div>,
    );
  } else if (phase.kind === 'available') {
    view = phase.aside
      ? small(`${phase.version} is ready`, `Ligpit ${phase.version} is ready. Show it.`)
      : slip(
          'available',
          <div className="upd-paper">
            <div className="upd-words">
              <h2>Ligpit {phase.version} is ready</h2>
              <button type="button" className="upd-link" onClick={() => onSeeNews(phase.version)}>See what’s new</button>
            </div>
            <div className="upd-acts">
              <button type="button" className="tb" onClick={act('later')}>Later</button>
              <button type="button" className="primary" onClick={act('download')}>Update</button>
            </div>
          </div>,
        );
  } else if (phase.kind === 'downloading') {
    const { received, total, version } = phase;
    const text = amount(received, total);
    view = slip(
      'downloading',
      <div className="upd-paper">
        <div className="upd-words">
          <h2>Getting Ligpit {version}</h2>
          <p className="mono">{text}</p>
        </div>
        <div className="upd-acts">
          <button type="button" className="secondary" onClick={act('stop')}>Stop</button>
        </div>
        <span
          className={`upd-line${total ? '' : ' unsized'}`}
          role="progressbar"
          aria-label={`Downloading Ligpit ${version}`}
          aria-valuetext={text}
          aria-valuemin={0}
          aria-valuemax={total ? 100 : undefined}
          aria-valuenow={total ? Math.min(100, Math.round((received / total) * 100)) : undefined}
        >
          <i style={total ? { width: `${Math.min(100, (received / total) * 100)}%` } : undefined} />
        </span>
      </div>,
    );
  } else if (phase.kind === 'ready') {
    if (phase.choice === 'nextOpen') view = small(`${phase.version} next time`, `Ligpit ${phase.version} will be put in when you next open it. Show the choice again.`);
    else {
      const waiting = phase.choice === 'restart';
      const line = waiting
        ? windows ? 'Ligpit closes and updates when your papers are done.' : 'Ligpit restarts when your papers are done.'
        : [windows ? 'Windows closes Ligpit and opens it again.' : '', papersBusy ? 'Ligpit waits for your papers first.' : ''].filter(Boolean).join(' ');
      view = slip(
        'ready',
        <div className="upd-paper">
          <div className="upd-words">
            <h2>{waiting ? 'Waiting for your papers' : `Ligpit ${phase.version} is downloaded`}</h2>
            {line && <p>{line}</p>}
          </div>
          <div className="upd-acts">
            <button type="button" className="tb" onClick={act('onNextOpen')}>When I next open Ligpit</button>
            {!waiting && <button type="button" className="primary" onClick={act('restart')}>{windows ? 'Close and update' : 'Restart to finish'}</button>}
          </div>
        </div>,
      );
    }
  } else if (phase.kind === 'failed') {
    const failed = failureWords(phase.why, phase.version, windows);
    if (phase.why === 'openFailed' && phase.aside) view = null;
    else
      view = phase.aside
        ? small(`${phase.version} not downloaded`, `Ligpit ${phase.version} was not downloaded. Show why.`)
        : slip(
            'failed',
            <div className="upd-paper">
              <div className="upd-words">
                <h2>{failed.title}</h2>
                <p>
                  {failed.line}
                  {phase.why === 'openFailed' || phase.why === 'unfinished' ? '' : ' Nothing on your computer has changed.'}
                </p>
              </div>
              <div className="upd-acts">
                <button type="button" className="tb" onClick={act('later')}>Later</button>
                {failed.act && (
                  <button type="button" className="secondary" onClick={act(phase.why === 'cannotReplace' ? 'openDownloadPage' : 'download')}>{failed.act}</button>
                )}
              </div>
            </div>,
          );
  } else if (phase.kind === 'done') {
    view = <Done key={phase.version} source={source} version={phase.version} date={phase.date} soundOn={soundOn} />;
  }

  return (
    <>
      {view}
      <div className="sr" role="status">{said}</div>
    </>
  );
}

/** How long the stamped slip stays, and how long it takes to go. */
export const DONE_MS = 5000;
const LEAVE_MS = 300;
const SEEN_MS = 600;

/** The stamp comes down once, as on a filed paper, and then the slip goes into the cabinet. */
function Done({ source, version, date, soundOn }: { source: UpdateSource; version: string; date: string; soundOn: () => boolean }) {
  const root = useRef<HTMLElement>(null);
  const sounded = useRef(false);
  const [leaving, setLeaving] = useState(false);
  useEffect(() => {
    if (!sounded.current && soundOn()) playSound('filed');
    sounded.current = true;
  }, [soundOn]);
  // Once means once: a stamp that was seen is not repeated when the desk comes back.
  useEffect(() => {
    const since = Date.now();
    return () => {
      if (Date.now() - since > SEEN_MS) source.send({ type: 'doneLeft' });
    };
  }, [source]);
  useEffect(() => {
    let timer: ReturnType<typeof setTimeout>;
    const go = () => {
      if (root.current?.matches(':hover')) timer = setTimeout(go, 2000);
      else if (!leaving) setLeaving(true);
    };
    timer = leaving ? setTimeout(() => source.send({ type: 'doneLeft' }), LEAVE_MS) : setTimeout(go, DONE_MS);
    return () => clearTimeout(timer);
  }, [source, leaving]);
  return (
    <section ref={root} className={`upd upd-done${leaving ? ' leaving' : ''}`} aria-label="Ligpit update">
      <div className="upd-sheet">
        <span className="stamp p-warranties">
          Updated to {version}
          <small>{formatDate(date)}</small>
        </span>
      </div>
    </section>
  );
}
