import { render, screen, waitFor } from '@testing-library/react';
import { emit } from '@tauri-apps/api/event';
import { afterEach, describe, expect, it, vi } from 'vitest';
import App from '../../App';
import { installFakeCore } from '../../dev/fakeCore';
import { fake } from '../../dev/papers';
import { createRealUpdateSource, type UpdateBackend } from './real';
import type { UpdateSnapshot } from '../../lib/ipc';

afterEach(() => vi.restoreAllMocks());

const snapshot: UpdateSnapshot = {
  checking: false,
  asked: false,
  lastChecked: null,
  lastAttemptDay: null,
  firstOpenedDay: '2026-12-24',
  installed: null,
  cached: { version: '0.2.0', date: '2026-12-25', notes: 'Sample notes.' },
  nextOpen: true,
  currentVersion: '0.1.0',
  platform: 'macos',
  available: true,
  canReplace: true,
};

describe('update slip on a hidden login start', () => {
  it('keeps the slip and the kept update out of sight until the window is opened', async () => {
    const core = installFakeCore({ inbox: [fake(1, 'warranty')], windowVisible: false });
    const calls: UpdateBackend = {
      state: vi.fn(async () => snapshot),
      answer: vi.fn(async () => {}),
      setChecking: vi.fn(async () => {}),
      markAsked: vi.fn(async () => {}),
      checkDaily: vi.fn(async () => ({ attempted: false, result: 'skipped', release: null, at: null })),
      checkNow: vi.fn(async () => ({ attempted: false, result: 'skipped', release: null, at: null })),
      download: vi.fn(async () => ({ version: '0.2.0', date: '2026-12-25', notes: 'Sample notes.' })),
      stop: vi.fn(async () => {}),
      chooseNextOpen: vi.fn(async () => {}),
      clearNextOpen: vi.fn(async () => {}),
      install: vi.fn(async () => {}),
      installNextOpen: vi.fn(async () => ({ status: 'notSet', release: null })),
      ackInstalled: vi.fn(async () => {}),
      openDownloadPage: vi.fn(async () => {}),
      onProgress: vi.fn(async () => () => {}),
    };
    const source = createRealUpdateSource({
      backend: calls,
      now: () => new Date(2026, 11, 25, 9, 0),
      autoListen: false,
      schedule: () => 1 as unknown as ReturnType<typeof setInterval>,
      cancelSchedule: () => {},
    });
    await source.start();
    render(<App updates={source} />);
    await waitFor(() => expect(document.documentElement.dataset.windowHidden).toBe('true'));
    await waitFor(() => expect(core.called('window_visibility_get')).toHaveLength(1));
    // Give the ready context time to try a next-open install while hidden.
    await new Promise((done) => setTimeout(done, 20));
    expect(calls.installNextOpen).not.toHaveBeenCalled();
    expect(document.querySelector('.upd')).toBeNull();
    expect(screen.queryByText('Ligpit 0.2.0 is downloaded')).toBeNull();

    await emit('window-visibility', true);
    await waitFor(() => expect(document.documentElement.dataset.windowHidden).toBeUndefined());
    await waitFor(() => expect(calls.installNextOpen).toHaveBeenCalledTimes(1));
    expect(await screen.findByText('Ligpit 0.2.0 is downloaded')).toBeInTheDocument();
    source.stop();
  });
});
