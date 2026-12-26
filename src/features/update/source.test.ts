import { afterEach, describe, expect, it, vi } from 'vitest';
import type { UpdateCheckReply, UpdateNextOpenReply, UpdateSnapshot } from '../../lib/ipc';
import { setUpdateNotes } from '../whatsnew/source';
import { createRealUpdateSource, entryFromUpdateNotes, type UpdateBackend } from './real';

const blank = (more: Partial<UpdateSnapshot> = {}): UpdateSnapshot => ({
  checking: false,
  asked: false,
  lastChecked: null,
  lastAttemptDay: null,
  firstOpenedDay: '2026-12-24',
  installed: null,
  cached: null,
  nextOpen: false,
  currentVersion: '0.1.0',
  platform: 'macos',
  available: true,
  canReplace: true,
  ...more,
});

const reply = (result: string, more: Partial<UpdateCheckReply> = {}): UpdateCheckReply => ({
  attempted: result !== 'skipped' && result !== 'unavailable',
  result,
  release: null,
  at: '2026-12-25T09:00:00Z',
  ...more,
});

function backend(snapshot: UpdateSnapshot, overrides: Partial<UpdateBackend> = {}) {
  return {
    state: vi.fn(async () => snapshot),
    answer: vi.fn(async () => {}),
    setChecking: vi.fn(async () => {}),
    markAsked: vi.fn(async () => {}),
    checkDaily: vi.fn(async () => reply('newest')),
    checkNow: vi.fn(async () => reply('newest')),
    download: vi.fn(async () => ({ version: '0.2.0', date: '2026-12-25', notes: 'Sample.' })),
    stop: vi.fn(async () => {}),
    chooseNextOpen: vi.fn(async () => {}),
    clearNextOpen: vi.fn(async () => {}),
    install: vi.fn(async () => {}),
    installNextOpen: vi.fn(async (): Promise<UpdateNextOpenReply> => ({ status: 'notSet', release: null })),
    ackInstalled: vi.fn(async () => {}),
    openDownloadPage: vi.fn(async () => {}),
    onProgress: vi.fn(async () => () => {}),
    ...overrides,
  };
}

function make(snapshot: UpdateSnapshot, clock: { now: Date }, overrides: Partial<UpdateBackend> = {}) {
  const calls = backend(snapshot, overrides);
  const timers: { task: () => void; ms: number }[] = [];
  const canceled: number[] = [];
  let next = 0;
  const source = createRealUpdateSource({
    backend: calls,
    now: () => clock.now,
    autoListen: false,
    schedule: (task, ms) => {
      timers.push({ task, ms });
      next += 1;
      return next as unknown as ReturnType<typeof setInterval>;
    },
    cancelSchedule: (timer) => {
      canceled.push(timer as unknown as number);
    },
  });
  return { source, calls, timers, canceled };
}

const flush = async () => {
  await Promise.resolve();
  await Promise.resolve();
  await new Promise((done) => setTimeout(done, 0));
};

afterEach(() => {
  setUpdateNotes(null);
  vi.restoreAllMocks();
});

describe('the real update source', () => {
  it('never asks on the first day, without a filed paper, while filing or when a layer is open', async () => {
    const clock = { now: new Date(2026, 11, 25, 9, 0) };
    const { source, calls } = make(blank({ firstOpenedDay: '2026-12-25' }), clock);
    await source.start();
    source.setContext({ ready: true, hasFiled: true });
    await flush();
    expect(source.getState().phase.kind).toBe('idle');

    // Later day, but no filed paper.
    const later = make(blank({ firstOpenedDay: '2026-12-24' }), clock);
    await later.source.start();
    later.source.setContext({ ready: true, hasFiled: false });
    await flush();
    expect(later.source.getState().phase.kind).toBe('idle');

    // Later day with a filed paper, while filing or a layer is open.
    later.source.setContext({ ready: true, hasFiled: true, filing: true });
    await flush();
    expect(later.source.getState().phase.kind).toBe('idle');
    later.source.setContext({ filing: false, layerOpen: true });
    await flush();
    expect(later.source.getState().phase.kind).toBe('idle');
    expect(later.calls.markAsked).not.toHaveBeenCalled();

    // Quiet desk on a later day: the one question.
    later.source.setContext({ layerOpen: false });
    await flush();
    expect(later.source.getState().phase.kind).toBe('ask');
    expect(later.source.getState().asked).toBe(true);
    expect(later.calls.markAsked).toHaveBeenCalledOnce();
    // Asked is saved and never asked again, even after a redraw/refresh.
    later.source.refresh();
    await flush();
    expect(later.calls.markAsked).toHaveBeenCalledOnce();
    expect(calls.markAsked).not.toHaveBeenCalledWith();
  });

  it('saves the answer: no stays off, yes looks now and on a later day only once', async () => {
    const clock = { now: new Date(2026, 11, 25, 9, 0) };
    const no = make(blank({ firstOpenedDay: '2026-12-24' }), clock);
    await no.source.start();
    no.source.setContext({ ready: true, hasFiled: true });
    await flush();
    expect(no.source.getState().phase.kind).toBe('ask');
    no.source.send({ type: 'answer', yes: false });
    await flush();
    expect(no.calls.answer).toHaveBeenCalledWith(false);
    expect(no.source.getState().checking).toBe(false);
    expect(no.calls.checkDaily).not.toHaveBeenCalled();

    const yes = make(blank({ firstOpenedDay: '2026-12-24' }), clock);
    await yes.source.start();
    yes.source.setContext({ ready: true, hasFiled: true });
    await flush();
    yes.source.send({ type: 'answer', yes: true });
    await flush();
    expect(yes.calls.answer).toHaveBeenCalledWith(true);
    expect(yes.source.getState().checking).toBe(true);
    expect(yes.calls.checkDaily).toHaveBeenCalledTimes(1);
    // Same day again: at most once a day.
    yes.source.refresh();
    yes.source.refresh();
    await flush();
    expect(yes.calls.checkDaily).toHaveBeenCalledTimes(1);
    // Sleep to the next day, or the clock moved forward: one look.
    clock.now = new Date(2026, 11, 26, 8, 0);
    yes.source.refresh();
    await flush();
    expect(yes.calls.checkDaily).toHaveBeenCalledTimes(2);
    // Clock turned back to the previous day: no new look.
    clock.now = new Date(2026, 11, 25, 23, 59);
    yes.source.refresh();
    await flush();
    expect(yes.calls.checkDaily).toHaveBeenCalledTimes(2);
  });

  it('a failed daily look says nothing on the desk', async () => {
    const clock = { now: new Date(2026, 11, 25, 9, 0) };
    const { source, calls } = make(blank({ checking: true, firstOpenedDay: '2026-12-24', lastAttemptDay: '2026-12-24' }), clock, {
      checkDaily: vi.fn(async () => reply('failed')),
    });
    await source.start();
    await flush();
    expect(calls.checkDaily).toHaveBeenCalledTimes(1);
    expect(source.getState().phase.kind).toBe('idle');
    expect(source.getState().look).toBe('noInternet');
  });

  it('keeps no timer while checking is off or updates are unavailable', async () => {
    const clock = { now: new Date(2026, 11, 25, 9, 0) };
    const off = make(blank({ checking: false }), clock);
    await off.source.start();
    await flush();
    expect(off.timers).toEqual([]);
    off.source.stop();

    const unavailable = make(blank({ available: false, checking: true }), clock);
    await unavailable.source.start();
    await flush();
    expect(unavailable.timers).toEqual([]);
    unavailable.source.stop();
  });

  it('wakes at most once an hour, reads the clock on waking, and still looks once a day', async () => {
    const clock = { now: new Date(2026, 11, 25, 9, 0) };
    const { source, calls, timers, canceled } = make(blank({ checking: true, lastAttemptDay: '2026-12-25' }), clock);
    await source.start();
    await flush();
    expect(calls.checkDaily).not.toHaveBeenCalled();
    expect(timers).toHaveLength(1);
    expect(timers[0]!.ms).toBeLessThanOrEqual(60 * 60 * 1000);
    expect(timers[0]!.ms).toBeGreaterThan(59 * 60 * 1000);

    // A sleeping laptop: the clock jumps 9 hours over midnight, then the
    // hourly timer fires and reads the clock instead of trusting its old delay.
    clock.now = new Date(2026, 11, 26, 6, 0, 0, 50);
    timers[0]!.task();
    await flush();
    expect(calls.checkDaily).toHaveBeenCalledTimes(1);
    expect(timers).toHaveLength(2);
    expect(timers[1]!.ms).toBeLessThanOrEqual(60 * 60 * 1000);
    // Further hourly wakes on the same local day do not look again.
    clock.now = new Date(2026, 11, 26, 10, 0, 0, 50);
    timers[1]!.task();
    await flush();
    expect(calls.checkDaily).toHaveBeenCalledTimes(1);
    expect(timers).toHaveLength(3);
    expect(timers[2]!.ms).toBeLessThanOrEqual(60 * 60 * 1000);
    // A clock set back a day is not a new day either.
    clock.now = new Date(2026, 11, 25, 10, 0, 0, 50);
    timers[2]!.task();
    await flush();
    expect(calls.checkDaily).toHaveBeenCalledTimes(1);
    expect(timers).toHaveLength(4);
    // Moving forward to the next local day looks once.
    clock.now = new Date(2026, 11, 27, 1, 0, 0, 50);
    timers[3]!.task();
    await flush();
    expect(calls.checkDaily).toHaveBeenCalledTimes(2);
    expect(timers).toHaveLength(5);

    source.send({ type: 'setChecking', on: false });
    await flush();
    expect(canceled).toContain(5);
    expect(timers).toHaveLength(5);
    source.stop();
  });

  it('caps the once-a-day look at an hour when the clock now or time zone jumps ahead or back', async () => {
    for (const [start, jump, expectedCalls] of [
      [new Date(2026, 11, 25, 14, 0), new Date(2026, 11, 25, 22, 0), 0], // +8 h, same local day
      [new Date(2026, 11, 25, 18, 0), new Date(2026, 11, 26, 2, 0), 1], // +8 h across midnight
      [new Date(2026, 11, 25, 23, 40), new Date(2026, 11, 26, 8, 40), 1], // 9 h sleep over midnight
      [new Date(2026, 11, 25, 10, 0), new Date(2026, 11, 24, 10, 0), 0], // clock set back a day
    ] as const) {
      const clock = { now: start };
      const { source, calls, timers } = make(blank({ checking: true, lastAttemptDay: '2026-12-25' }), clock);
      await source.start();
      await flush();
      expect(timers).toHaveLength(1);
      expect(timers[0]!.ms).toBeLessThanOrEqual(60 * 60 * 1000);
      clock.now = jump;
      timers[0]!.task();
      await flush();
      expect(calls.checkDaily).toHaveBeenCalledTimes(expectedCalls);
      expect(timers).toHaveLength(2);
      expect(timers[1]!.ms).toBeLessThanOrEqual(60 * 60 * 1000);
      // Another hourly wake on the same (possibly new) day still does not look twice.
      timers[1]!.task();
      await flush();
      expect(calls.checkDaily).toHaveBeenCalledTimes(expectedCalls);
      source.stop();
    }
  });

  it('starts and stops the midnight timer when checking changes', async () => {
    const clock = { now: new Date(2026, 11, 25, 9, 0) };
    const { source, timers, canceled } = make(blank({ checking: false, lastAttemptDay: '2026-12-25' }), clock);
    await source.start();
    await flush();
    expect(timers).toHaveLength(0);
    source.send({ type: 'setChecking', on: true });
    await flush();
    expect(timers).toHaveLength(1);
    expect(timers[0]!.ms).toBeGreaterThan(60_000);
    source.send({ type: 'setChecking', on: false });
    await flush();
    expect(canceled).toContain(1);
    source.stop();
    expect(canceled).toContain(1);
  });

  it('waits for the papers to be quiet before restarting, and keeps next-open for the next start', async () => {
    const clock = { now: new Date(2026, 11, 25, 9, 0) };
    const cached = { version: '0.2.0', date: '2026-12-25', notes: 'Sample notes.' };
    const { source, calls, timers } = make(blank({ checking: true, cached }), clock);
    await source.start();
    await flush();
    expect(source.getState().phase).toMatchObject({ kind: 'ready', version: '0.2.0', choice: 'none' });
    source.setContext({ ready: true, papersBusy: true });
    source.send({ type: 'restart' });
    await flush();
    expect(calls.install).not.toHaveBeenCalled();
    expect(source.getState().phase).toMatchObject({ kind: 'ready', choice: 'restart' });
    source.setContext({ papersBusy: false });
    await flush();
    expect(calls.install).toHaveBeenCalledTimes(1);
    expect(timers.length).toBe(1); // only the daily timer

    const next = make(blank({ checking: true, cached, nextOpen: true }), clock);
    await next.source.start();
    await flush();
    // Waiting for the desk to be ready.
    expect(next.calls.installNextOpen).not.toHaveBeenCalled();
    next.source.setContext({ ready: true, papersBusy: false });
    await flush();
    expect(next.calls.installNextOpen).toHaveBeenCalledTimes(1);
  });

  it('throws a discarded next-open file away without leaving a failure on the desk', async () => {
    const clock = { now: new Date(2026, 11, 25, 9, 0) };
    const cached = { version: '0.2.0', date: '2026-12-25', notes: 'Sample notes.' };
    const { source, calls } = make(blank({ cached, nextOpen: true }), clock, {
      installNextOpen: vi.fn(async () => ({ status: 'discarded', release: null })),
    });
    await source.start();
    source.setContext({ ready: true, papersBusy: false });
    await flush();
    expect(calls.installNextOpen).toHaveBeenCalledTimes(1);
    expect(source.getState().phase.kind).toBe('idle');
  });

  it('shows Updated to once until the stamp leaves, then acknowledges it', async () => {
    const clock = { now: new Date(2026, 11, 25, 9, 0) };
    const { source, calls } = make(blank({ installed: { version: '0.1.0', date: '2026-12-25' } }), clock);
    await source.start();
    expect(source.getState().phase).toEqual({ kind: 'done', version: '0.1.0', date: '2026-12-25' });
    source.send({ type: 'doneLeft' });
    await flush();
    expect(calls.ackInstalled).toHaveBeenCalledOnce();
    expect(source.getState().phase.kind).toBe('idle');
  });

  it('refuses to download before any request when Ligpit cannot replace itself here', async () => {
    const clock = { now: new Date(2026, 11, 25, 9, 0) };
    const { source, calls } = make(blank({ canReplace: false }), clock, {
      checkNow: vi.fn(async () => reply('found', { release: { version: '0.2.0', date: '2026-12-25', notes: 'Sample.' } })),
    });
    await source.start();
    source.send({ type: 'checkNow' });
    await flush();
    expect(source.getState().phase.kind).toBe('available');
    source.send({ type: 'download' });
    await flush();
    expect(calls.download).not.toHaveBeenCalled();
    expect(source.getState().phase).toMatchObject({ kind: 'failed', why: 'cannotReplace', aside: false });
  });

  it('keeps update notes as plain text, with no working links, markup or script', () => {
    const entry = entryFromUpdateNotes(
      '0.2.0',
      '2026-12-25',
      'New: **bold** [link](https://example.test) <script>alert(1)</script>\n\nSecond line.',
    )!;
    expect(entry.version).toBe('0.2.0');
    expect(entry.intro.every((token) => token.type === 'text')).toBe(true);
    expect(entry.sections).toEqual([]);
    expect(entryFromUpdateNotes('0.2.0', '2026-12-25', 'x'.repeat(20_001))).toBeNull();
  });

  it('keeps folder and install failures apart from a bad file check', async () => {
    const clock = { now: new Date(2026, 11, 25, 9, 0) };
    for (const [code, why] of [['storage', 'storage'], ['installFailed', 'installFailed'], ['openFailed', 'installFailed']] as const) {
      const { source, calls } = make(blank({ checking: true, cached: { version: '0.2.0', date: '2026-12-25', notes: 'Sample.' } }), clock, {
        install: vi.fn(async () => { throw { code }; }),
      });
      await source.start();
      await flush();
      source.send({ type: 'restart' });
      await flush();
      expect(calls.install).toHaveBeenCalledTimes(1);
      expect(source.getState().phase).toMatchObject({ kind: 'failed', why, version: '0.2.0' });
    }

    const download = make(blank({ checking: true, canReplace: true }), clock, {
      checkNow: vi.fn(async () => reply('found', { release: { version: '0.2.0', date: '2026-12-25', notes: 'Sample.' } })),
      download: vi.fn(async () => { throw { code: 'storage' }; }),
    });
    await download.source.start();
    download.source.send({ type: 'checkNow' });
    await flush();
    download.source.send({ type: 'download' });
    await flush();
    const failedPhase = download.source.getState().phase;
    expect(failedPhase).toMatchObject({ kind: 'failed', why: 'storage', version: '0.2.0' });
    expect(failedPhase.kind === 'failed' ? failedPhase.why : '').not.toBe('badFile');
  });

  it('removes its window wake listeners in stop, apart from state listeners', async () => {
    const addFocus = vi.spyOn(window, 'addEventListener');
    const removeFocus = vi.spyOn(window, 'removeEventListener');
    const addVisibility = vi.spyOn(document, 'addEventListener');
    const removeVisibility = vi.spyOn(document, 'removeEventListener');
    const calls = backend(blank());
    const source = createRealUpdateSource({
      backend: calls,
      now: () => new Date(2026, 11, 25, 9, 0),
      schedule: () => 1 as unknown as ReturnType<typeof setInterval>,
      cancelSchedule: () => {},
    });
    const listener = vi.fn();
    const unsubscribe = source.subscribe(listener);
    await source.start();
    expect(addFocus.mock.calls.some(([name]) => name === 'focus')).toBe(true);
    expect(addVisibility.mock.calls.some(([name]) => name === 'visibilitychange')).toBe(true);
    source.stop();
    expect(removeFocus.mock.calls.some(([name]) => name === 'focus')).toBe(true);
    expect(removeVisibility.mock.calls.some(([name]) => name === 'visibilitychange')).toBe(true);
    expect(calls.stop).not.toHaveBeenCalled();
    unsubscribe();
  });

  it('shows no slip when a daily look is turned off while it runs, but Check now still answers', async () => {
    const clock = { now: new Date(2026, 11, 25, 9, 0) };
    let finish!: (value: UpdateCheckReply) => void;
    const slow = new Promise<UpdateCheckReply>((resolve) => { finish = resolve; });
    const daily = make(blank({ checking: true, firstOpenedDay: '2026-12-24' }), clock, {
      checkDaily: vi.fn(async () => slow),
    });
    await daily.source.start();
    await flush();
    expect(daily.source.getState().phase.kind).toBe('idle');
    daily.source.send({ type: 'setChecking', on: false });
    await flush();
    finish(reply('skipped'));
    await flush();
    expect(daily.source.getState().phase.kind).toBe('idle');
    expect(daily.source.getState().checking).toBe(false);

    const now = make(blank({ checking: false }), clock, {
      checkNow: vi.fn(async () => reply('found', { release: { version: '0.2.0', date: '2026-12-25', notes: 'Sample.' } })),
    });
    await now.source.start();
    now.source.send({ type: 'checkNow' });
    await flush();
    expect(now.calls.checkNow).toHaveBeenCalledTimes(1);
    expect(now.source.getState().phase).toMatchObject({ kind: 'available', version: '0.2.0' });
  });


  it('a hidden login start does not install a kept next-open update until the window is shown', async () => {
    const clock = { now: new Date(2026, 11, 25, 9, 0) };
    const cached = { version: '0.2.0', date: '2026-12-25', notes: 'Sample notes.' };
    const hidden = make(blank({ checking: true, cached, nextOpen: true }), clock);
    await hidden.source.start();
    const hiddenContext = { ready: true, hasFiled: true, filing: false, layerOpen: false, papersBusy: false, windowShown: false };
    hidden.source.setContext(hiddenContext);
    await flush();
    expect(hidden.calls.checkDaily).toHaveBeenCalledTimes(1);
    expect(hidden.calls.installNextOpen).not.toHaveBeenCalled();
    expect(hidden.calls.install).not.toHaveBeenCalled();
    expect(hidden.source.getState().phase).toMatchObject({ kind: 'ready', version: '0.2.0', choice: 'nextOpen' });
    const shown = { windowShown: true };
    hidden.source.setContext(shown);
    await flush();
    expect(hidden.calls.installNextOpen).toHaveBeenCalledTimes(1);

    const off = make(blank({ checking: false, cached, nextOpen: true }), clock);
    await off.source.start();
    off.source.setContext(hiddenContext);
    await flush();
    expect(off.calls.checkDaily).not.toHaveBeenCalled();
    expect(off.calls.installNextOpen).not.toHaveBeenCalled();
  });

  it('a hidden login start keeps the one question for when the window is opened', async () => {
    const clock = { now: new Date(2026, 11, 25, 9, 0) };
    const hidden = make(blank({ checking: false, firstOpenedDay: '2026-12-24' }), clock);
    await hidden.source.start();
    const hiddenContext = { ready: true, hasFiled: true, filing: false, layerOpen: false, papersBusy: false, windowShown: false };
    hidden.source.setContext(hiddenContext);
    await flush();
    expect(hidden.calls.checkDaily).not.toHaveBeenCalled();
    expect(hidden.calls.markAsked).not.toHaveBeenCalled();
    expect(hidden.source.getState().phase.kind).toBe('idle');
    const shown = { windowShown: true };
    hidden.source.setContext(shown);
    await flush();
    expect(hidden.calls.markAsked).toHaveBeenCalledTimes(1);
    expect(hidden.source.getState().phase.kind).toBe('ask');
  });

  it('keeps a download going when the window is hidden, and only Stop cancels it', async () => {
    const clock = { now: new Date(2026, 11, 25, 9, 0) };
    let finish!: (value: { version: string; date: string; notes: string }) => void;
    const download = new Promise<{ version: string; date: string; notes: string }>((resolve) => { finish = resolve; });
    const { source, calls } = make(blank({ checking: true }), clock, {
      checkNow: vi.fn(async () => reply('found', { release: { version: '0.2.0', date: '2026-12-25', notes: 'Sample.' } })),
      download: vi.fn(async () => download),
    });
    await source.start();
    await flush();
    source.send({ type: 'checkNow' });
    await flush();
    expect(source.getState().phase.kind).toBe('available');
    source.send({ type: 'download' });
    await flush();
    expect(source.getState().phase.kind).toBe('downloading');
    const hidden = { windowShown: false };
    source.setContext(hidden);
    await flush();
    expect(calls.stop).not.toHaveBeenCalled();
    finish({ version: '0.2.0', date: '2026-12-25', notes: 'Sample.' });
    await flush();
    expect(source.getState().phase).toMatchObject({ kind: 'ready', version: '0.2.0', choice: 'none' });
  });

  it('feeds latest.json notes to the same plain-text What’s new reader and keeps old wording gone', async () => {
    const entry = entryFromUpdateNotes(
      '0.2.0',
      '2026-12-25',
      'Trial notes with <b>markup</b> and **bold** and [link](https://example.test).',
    )!;
    setUpdateNotes(entry);
    const { source } = await import('../whatsnew/source');
    const entries = await source.load();
    expect(entries[0]).toBe(entry);
    expect(entry.intro.every((token) => token.type === 'text')).toBe(true);
    expect(entry.sections).toEqual([]);
    setUpdateNotes(null);
    const without = await source.load();
    expect(without[0]).not.toBe(entry);
  });

});
