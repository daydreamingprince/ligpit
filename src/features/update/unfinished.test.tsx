import { render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import type { UpdateSnapshot } from '../../lib/ipc';
import { createRealUpdateSource, type UpdateBackend } from './real';
import { UpdateSlip } from './UpdateSlip';

const snapshot: UpdateSnapshot = {
  checking: true,
  asked: true,
  lastChecked: null,
  lastAttemptDay: null,
  firstOpenedDay: '2026-12-24',
  installed: null,
  unfinished: { version: '0.3.0', date: '2026-12-25' },
  cached: null,
  nextOpen: false,
  currentVersion: '0.2.0',
  platform: 'windows',
  available: true,
  canReplace: true,
};

function backend(patch: Partial<UpdateBackend> = {}): UpdateBackend {
  return {
    state: vi.fn(async () => snapshot),
    answer: vi.fn(async () => {}),
    setChecking: vi.fn(async () => {}),
    markAsked: vi.fn(async () => {}),
    checkDaily: vi.fn(async () => ({ attempted: true, result: 'found', release: { version: '0.3.0', date: '2026-12-25', notes: 'Sample notes.' }, at: null })),
    checkNow: vi.fn(async () => ({ attempted: false, result: 'skipped', release: null, at: null })),
    download: vi.fn(async () => ({ version: '0.3.0', date: '2026-12-25', notes: 'Sample notes.' })),
    stop: vi.fn(async () => {}),
    chooseNextOpen: vi.fn(async () => {}),
    clearNextOpen: vi.fn(async () => {}),
    install: vi.fn(async () => {}),
    installNextOpen: vi.fn(async () => ({ status: 'notSet', release: null })),
    ackInstalled: vi.fn(async () => {}),
    openDownloadPage: vi.fn(async () => {}),
    onProgress: vi.fn(async () => () => {}),
    ...patch,
  };
}

async function started(calls: UpdateBackend) {
  const source = createRealUpdateSource({
    backend: calls,
    now: () => new Date(2026, 11, 26, 9, 0),
    autoListen: false,
    schedule: () => 1 as unknown as ReturnType<typeof setInterval>,
    cancelSchedule: () => {},
  });
  await source.start();
  await new Promise((done) => setTimeout(done, 0));
  return source;
}

const shown = { ready: true, hasFiled: true, filing: false, layerOpen: false, papersBusy: false, windowShown: true };

describe('an update that did not finish', () => {
  it('says so in the slip, and a later look does not paint over it', async () => {
    const calls = backend();
    const source = await started(calls);
    expect(calls.checkDaily).toHaveBeenCalled();
    expect(source.getState().phase).toMatchObject({ kind: 'failed', why: 'unfinished', version: '0.3.0' });
    render(<UpdateSlip source={source} onSeeNews={() => {}} />);
    expect(screen.getByRole('heading', { name: 'The update didn’t finish' })).toBeInTheDocument();
    expect(screen.queryByText(/Nothing on your computer has changed/)).toBeNull();
    screen.getByRole('button', { name: 'Try again' }).click();
    expect(calls.download).toHaveBeenCalledTimes(1);
    source.stop();
  });

  it('counts as told only once the window has shown it, and Later closes it', async () => {
    const calls = backend();
    const source = await started(calls);
    source.setContext({ ...shown, windowShown: false });
    expect(calls.ackInstalled).not.toHaveBeenCalled();
    source.setContext(shown);
    source.setContext(shown);
    expect(calls.ackInstalled).toHaveBeenCalledTimes(1);
    source.send({ type: 'later' });
    expect(source.getState().phase).toEqual({ kind: 'idle' });
    source.stop();
  });
});

describe('an install chosen for the next open that fails', () => {
  it('is not tried again by itself', async () => {
    const calls = backend({
      state: vi.fn(async () => ({
        ...snapshot, checking: false, unfinished: null, cached: { version: '0.3.0', date: '2026-12-25', notes: 'Sample notes.' }, nextOpen: true,
      })),
      installNextOpen: vi.fn(async () => { throw { code: 'installFailed' }; }),
    });
    const source = await started(calls);
    source.setContext(shown);
    await new Promise((done) => setTimeout(done, 0));
    expect(source.getState().phase).toMatchObject({ kind: 'failed', why: 'installFailed' });
    source.setContext(shown);
    source.refresh();
    await new Promise((done) => setTimeout(done, 0));
    expect(calls.installNextOpen).toHaveBeenCalledTimes(1);
    source.stop();
  });
});
