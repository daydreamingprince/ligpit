// Development only: every state of the update slip, on the real desk with made-up news.
import { createElement, Fragment } from 'react';
import { createRoot } from 'react-dom/client';
import { createPortal } from 'react-dom';
import { parseChangelog } from '../../../scripts/changelog.mjs';
import type { Scene } from '../../dev/scenes';
import { AboutScreen } from '../about/AboutScreen';
import { WhatsNew } from '../whatsnew/WhatsNew';
import { source as newsSource } from '../whatsnew/source';
import { pretendSource } from './pretend';
import { UpdateSlip } from './UpdateSlip';
import type { UpdatePhase, UpdateState } from './state';

const MB = 1_000_000;
const version = '0.3';

async function found(selector: string) {
  for (let i = 0; i < 50; i += 1) {
    const element = document.querySelector<HTMLElement>(selector);
    if (element) return element;
    await new Promise((done) => setTimeout(done, 100));
  }
  return null;
}

const host = () => document.body.appendChild(document.createElement('div'));

/** Made-up notes, so that "See what's new" has something to open. */
function openNews() {
  newsSource.load = async () =>
    parseChangelog('# Samples\n\n## [0.3.0] - 2027-04-18\n\n### Added\n\n- Sample: a seventh drawer for letters.\n\n### Fixed\n\n- Sample: dates written as `03/04/27` are marked for checking.\n').versions;
  const root = createRoot(host());
  root.render(createElement(WhatsNew, { onBack: () => root.unmount(), backLabel: 'Desk' }));
}

/** Where App.tsx would have it: inside the ledge. */
async function mount(state: Partial<UpdateState>, windows: boolean) {
  const ledge = await found('.ledge');
  if (!ledge) return;
  const source = pretendSource(state, true);
  const slip = createElement(UpdateSlip, { source, windows, onSeeNews: openNews, soundOn: () => true });
  createRoot(host()).render(createElement(Fragment, null, createPortal(slip, ledge)));
  Object.assign(window, { ligpitUpdate: source });
}

async function about(state: Partial<UpdateState>) {
  await found('.ledge');
  const root = createRoot(host());
  const updates = pretendSource(state, true);
  root.render(createElement(AboutScreen, { onClose: () => root.unmount(), onOpenLink: () => {}, updates }));
  Object.assign(window, { ligpitUpdate: updates });
}

/** Something is nearly due, so the slip always has the day calendar for a neighbour. */
const DUE = { items: [{ title: 'Northlight power bill', shelf: 'Bills' as const, in: -4 }, { title: 'Meridian water bill', shelf: 'Bills' as const, in: 0 }] };

export function updateScenes(desk: Scene['scenario']): Record<string, Scene> {
  const base = { ...desk, reminders: DUE };
  const slip = (title: string, phase: UpdatePhase, more: Partial<UpdateState> = {}, windows = false, scenario = base): Scene => ({
    title: `Update: ${title}`,
    scenario,
    after: () => void mount({ phase, checking: phase.kind !== 'ask', asked: true, ...more }, windows),
  });
  const downloading = (total: number | null): UpdatePhase => ({ kind: 'downloading', version, received: 4 * MB, total });
  const ready = (choice: 'none' | 'restart' | 'nextOpen' = 'none'): UpdatePhase => ({ kind: 'ready', version, choice });
  const failed = (why: Extract<UpdatePhase, { kind: 'failed' }>['why']): UpdatePhase => ({ kind: 'failed', version, why, aside: false });
  const available: UpdatePhase = { kind: 'available', version, aside: false };
  const corner = (title: string, more: Partial<UpdateState>): Scene => ({
    title: `Update, About: ${title}`,
    scenario: base,
    after: () => void about(more),
  });
  const today = new Date();
  today.setHours(9, 14, 0, 0);
  const lastChecked = today.toISOString();
  return {
    'update-ask': slip('the one question', { kind: 'ask' }),
    'update-available': slip('a new version is ready', available),
    'update-available-empty': slip('a new version, clear desk', available, {}, false, { shelves: base.shelves, reminders: DUE }),
    'update-aside': slip('put aside', { kind: 'available', version, aside: true }),
    'update-downloading': slip('downloading', downloading(11 * MB)),
    'update-downloading-unsized': slip('downloading, size not known', downloading(null)),
    'update-restart': slip('ready to restart', ready()),
    'update-restart-busy': slip('ready, papers still being read', ready(), { papersBusy: true }),
    'update-restart-waiting': slip('waiting for papers', ready('restart'), { papersBusy: true }),
    'update-next-open': slip('when I next open Ligpit', ready('nextOpen')),
    'update-done': slip('done', { kind: 'done', version, date: '2026-12-25' }),
    'update-offline': slip('no internet', failed('offline')),
    'update-stopped': slip('stopped half way', failed('stopped')),
    'update-bad-file': slip('did not pass its check', failed('badFile')),
    'update-disk-full': slip('disk full', failed('diskFull')),
    'update-open-failed': slip('updated, could not open again', failed('openFailed')),
    'update-unfinished': slip('the last update did not finish', failed('unfinished')),
    'update-cannot-replace': slip('cannot replace itself', failed('cannotReplace')),
    'update-windows-restart': slip('Windows, ready', ready(), {}, true),
    'update-windows-waiting': slip('Windows, waiting for papers', ready('restart'), { papersBusy: true }, true),
    'update-windows-cannot': slip('Windows, cannot replace itself', failed('cannotReplace'), {}, true),
    'update-about-off': corner('switched off', {}),
    'update-about-on': corner('on, newest', { checking: true, asked: true, lastChecked, look: 'newest' }),
    'update-about-newer': corner('a new version found', { checking: true, asked: true, lastChecked, phase: available }),
    'update-about-no-internet': corner('no internet', { checking: true, asked: true, lastChecked, look: 'noInternet' }),
  };
}
