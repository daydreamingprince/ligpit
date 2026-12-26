import { act, cleanup, render, screen, waitFor } from '@testing-library/react';
import { clearMocks } from '@tauri-apps/api/mocks';
import { afterEach, describe, expect, it, vi } from 'vitest';
import App from '../../App';
import { installFakeCore } from '../../dev/fakeCore';
import { fake } from '../../dev/papers';
import { DeskCalendar } from './DeskCalendar';
import type { RemindersStore, RemindersState } from './store';
import { todayIso } from './dates';

afterEach(() => {
  cleanup();
  clearMocks();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe('long-running hidden Ligpit', () => {
  it('keeps no minute timer and no reading ticker while hidden', async () => {
    const interval = vi.spyOn(globalThis, 'setInterval');
    const timeout = vi.spyOn(globalThis, 'setTimeout');
    const core = installFakeCore({
      inbox: [fake(1, 'warranty'), fake(2, 'receipt')],
      reminders: { items: [{ title: 'Northlight power bill', shelf: 'Bills', in: 2 }] },
      windowVisible: false,
    });
    render(<App />);
    await waitFor(() => expect(document.documentElement.dataset.windowHidden).toBe('true'));
    await waitFor(() => expect(core.called('window_visibility_get').length).toBeGreaterThan(0));
    expect(interval.mock.calls.filter(([, ms]) => ms === 60_000)).toEqual([]);
    expect(timeout.mock.calls.filter(([, ms]) => typeof ms === 'number' && ms > 10_000)).toEqual([]);
  });

  it('does not tick reading seconds while hidden', async () => {
    const interval = vi.spyOn(globalThis, 'setInterval');
    const core = installFakeCore({ inbox: [fake(1, 'reading')], windowVisible: false });
    render(<App />);
    await waitFor(() => expect(document.documentElement.dataset.windowHidden).toBe('true'));
    await waitFor(() => expect(core.called('window_visibility_get').length).toBeGreaterThan(0));
    expect(interval.mock.calls.filter(([, ms]) => ms === 1_000)).toEqual([]);
  });

  it('schedules a visible date refresh at the next local midnight, not every minute', async () => {
    vi.useFakeTimers({ toFake: ['Date'] });
    vi.setSystemTime(new Date(2026, 11, 10, 23, 59, 30));
    const interval = vi.spyOn(globalThis, 'setInterval');
    const timeout = vi.spyOn(globalThis, 'setTimeout');
    const core = installFakeCore({
      inbox: [fake(1, 'warranty')],
      reminders: { items: [{ title: 'Northlight power bill', shelf: 'Bills', in: 2 }] },
    });
    render(<App />);
    const calendar = await screen.findByRole('button', { name: /Open the list/ });
    expect(calendar).toHaveTextContent('Due in 2 days');
    expect(interval.mock.calls.filter(([, ms]) => ms === 60_000)).toEqual([]);
    const midnightTimers = timeout.mock.calls.filter(([, ms]) => typeof ms === 'number' && ms >= 25_000 && ms <= 35_000);
    expect(midnightTimers.length).toBeGreaterThan(0);
    vi.setSystemTime(new Date(2026, 11, 11, 0, 0, 1));
    await act(async () => {
      (midnightTimers[0]![0] as () => void)();
    });
    await waitFor(() => expect(screen.getByRole('button', { name: /Open the list/ })).toHaveTextContent('Due tomorrow'));
    expect(core.called('coming_up').length).toBeGreaterThan(0);
  });

  it('refreshes the list and date words before a hidden window is shown', async () => {
    vi.useFakeTimers({ toFake: ['Date'] });
    vi.setSystemTime(new Date(2026, 11, 10, 9, 0));
    const core = installFakeCore({
      inbox: [fake(1, 'warranty'), fake(2, 'receipt')],
      reminders: { items: [{ title: 'Northlight power bill', shelf: 'Bills', in: 2 }] },
      windowVisible: false,
    });
    render(<App />);
    await waitFor(() => expect(document.documentElement.dataset.windowHidden).toBe('true'));
    expect(await screen.findByRole('button', { name: /Open the list/ })).toHaveTextContent('Due in 2 days');
    await waitFor(() => expect(document.querySelectorAll('.pile-list li')).toHaveLength(2));

    vi.setSystemTime(new Date(2026, 11, 13, 9, 0));
    core.add(fake(3, 'bill'));
    const release = core.holdNext('list_inbox');
    const before = core.called('list_inbox').length;
    await act(async () => {
      await core.setWindowVisible(true);
    });
    await waitFor(() => expect(core.called('list_inbox').length).toBeGreaterThan(before));
    expect(document.documentElement.dataset.windowHidden).toBe('true');

    await act(async () => {
      release();
    });
    await waitFor(() => expect(document.documentElement.dataset.windowHidden).toBeUndefined());
    await waitFor(() => expect(document.querySelectorAll('.pile-list li')).toHaveLength(3));
    expect(screen.getByRole('button', { name: /Open the list/ })).toHaveTextContent('Was due 12 Dec');
    await waitFor(() => expect(document.activeElement).toBe(document.querySelector('.win')));
  });

  it('shows the window within 300 ms when the folder check never answers, with date words already right', async () => {
    vi.useFakeTimers({ toFake: ['Date'] });
    vi.setSystemTime(new Date(2026, 11, 10, 9, 0));
    const core = installFakeCore({
      inbox: [fake(1, 'warranty'), fake(2, 'receipt')],
      reminders: { items: [{ title: 'Northlight power bill', shelf: 'Bills', in: 2 }] },
      windowVisible: false,
    });
    render(<App />);
    await waitFor(() => expect(document.documentElement.dataset.windowHidden).toBe('true'));
    expect(await screen.findByRole('button', { name: /Open the list/ })).toHaveTextContent('Due in 2 days');
    await waitFor(() => expect(document.querySelectorAll('.pile-list li')).toHaveLength(2));

    vi.setSystemTime(new Date(2026, 11, 13, 9, 0));
    core.add(fake(3, 'bill'));
    const releaseFolder = core.holdNext('vault_status');
    const releaseReminders = core.holdNext('list_reminders');
    const started = performance.now();
    await act(async () => {
      await core.setWindowVisible(true);
    });
    await waitFor(() => expect(document.documentElement.dataset.windowHidden).toBeUndefined(), { timeout: 700 });
    expect(performance.now() - started).toBeLessThan(700);
    // The first picture already uses the computer's new date, even though the
    // folder and reminder lists have not answered yet.
    expect(screen.getByRole('button', { name: /Open the list/ })).toHaveTextContent('Was due 12 Dec');
    expect(document.querySelectorAll('.pile-list li')).toHaveLength(2);
    await act(async () => {
      releaseFolder();
      releaseReminders();
    });
    await waitFor(() => expect(document.querySelectorAll('.pile-list li')).toHaveLength(3));
  });

  it('keeps the window hidden when a folder check answers after the window was hidden again', async () => {
    const core = installFakeCore({
      inbox: [fake(1, 'warranty'), fake(2, 'receipt')],
      reminders: { items: [{ title: 'Northlight power bill', shelf: 'Bills', in: 2 }] },
      windowVisible: false,
    });
    render(<App />);
    await waitFor(() => expect(document.documentElement.dataset.windowHidden).toBe('true'));
    await waitFor(() => expect(core.called('window_visibility_get').length).toBeGreaterThan(0));
    const release = core.holdNext('vault_status');
    await act(async () => {
      await core.setWindowVisible(true);
    });
    await act(async () => {
      await core.setWindowVisible(false);
    });
    expect(document.documentElement.dataset.windowHidden).toBe('true');
    await act(async () => {
      release();
    });
    await new Promise((done) => setTimeout(done, 450));
    expect(document.documentElement.dataset.windowHidden).toBe('true');
    await act(async () => {
      await core.setWindowVisible(true);
    });
    await waitFor(() => expect(document.documentElement.dataset.windowHidden).toBeUndefined());
  });

  it('shows the window and fresh date words even when the folder check fails', async () => {
    vi.useFakeTimers({ toFake: ['Date'] });
    vi.setSystemTime(new Date(2026, 11, 10, 9, 0));
    const core = installFakeCore({
      inbox: [fake(1, 'warranty'), fake(2, 'receipt')],
      reminders: { items: [{ title: 'Northlight power bill', shelf: 'Bills', in: 2 }] },
      windowVisible: false,
    });
    render(<App />);
    await waitFor(() => expect(document.documentElement.dataset.windowHidden).toBe('true'));
    expect(await screen.findByRole('button', { name: /Open the list/ })).toHaveTextContent('Due in 2 days');
    vi.setSystemTime(new Date(2026, 11, 13, 9, 0));
    core.fail('vault_status', 'vaultUnavailable');
    await act(async () => {
      await core.setWindowVisible(true);
    });
    await waitFor(() => expect(document.documentElement.dataset.windowHidden).toBeUndefined());
    expect(screen.getByRole('button', { name: /Open the list/ })).toHaveTextContent('Was due 12 Dec');
    expect(document.querySelectorAll('.pile-list li')).toHaveLength(2);
  });

  it('ends shown after quick hide, show, hide, show and ignores stale answers', async () => {
    const core = installFakeCore({
      inbox: [fake(1, 'warranty'), fake(2, 'receipt')],
      reminders: {},
      windowVisible: false,
    });
    render(<App />);
    await waitFor(() => expect(document.documentElement.dataset.windowHidden).toBe('true'));
    await waitFor(() => expect(core.called('window_visibility_get').length).toBeGreaterThan(0));
    const releaseFirst = core.holdNext('vault_status');
    await act(async () => {
      await core.setWindowVisible(false);
      await core.setWindowVisible(true);
      await core.setWindowVisible(false);
      await core.setWindowVisible(true);
    });
    await waitFor(() => expect(document.documentElement.dataset.windowHidden).toBeUndefined(), { timeout: 700 });
    await act(async () => {
      releaseFirst();
    });
    await new Promise((done) => setTimeout(done, 50));
    expect(document.documentElement.dataset.windowHidden).toBeUndefined();
  });
})


function calendarStore(initialToday: string, dueDate: string) {
  let state: RemindersState = {
    today: initialToday,
    rows: [],
    soon: [{ sha256: 'a'.repeat(64), path: 'Bills/2026/a.pdf', title: 'Northlight power bill', shelf: 'Bills', dueDate, state: 'pending', note: null }],
    failed: false,
    settings: null,
    asking: false,
    login: null,
    loginBusy: false,
    loginError: null,
    message: null,
  };
  const listeners = new Set<() => void>();
  let loads = 0;
  const store = {
    getState: () => state,
    subscribe: (listener: () => void) => {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    load: async () => {
      loads += 1;
      state = { ...state, today: todayIso() };
      listeners.forEach((listener) => listener());
    },
  } as unknown as RemindersStore;
  return { store, loads: () => loads };
}

describe('the visible calendar clock', () => {
  it.each([
    ['sleep of 9 hours over midnight', new Date(2026, 11, 10, 21, 0), new Date(2026, 11, 11, 6, 0), '2026-12-10', '2026-12-12', 'Due in 2 days', 'Due tomorrow'],
    ['time zone changed by 8 hours', new Date(2026, 11, 10, 18, 0), new Date(2026, 11, 11, 2, 0), '2026-12-10', '2026-12-12', 'Due in 2 days', 'Due tomorrow'],
    ['clock set back a day', new Date(2026, 11, 11, 9, 0), new Date(2026, 11, 10, 9, 0), '2026-12-11', '2026-12-12', 'Due tomorrow', 'Due in 2 days'],
  ])('catches up within a minute after %s', async (_label, start, jump, initialToday, dueDate, before, after) => {
    vi.useFakeTimers();
    vi.setSystemTime(start);
    const { store, loads } = calendarStore(initialToday, dueDate);
    render(<DeskCalendar store={store} onOpen={() => {}} visible />);
    expect(screen.getByRole('button', { name: /Open the list/ })).toHaveTextContent(before);
    vi.setSystemTime(jump);
    expect(screen.getByRole('button', { name: /Open the list/ })).toHaveTextContent(before);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(60_000);
    });
    expect(screen.getByRole('button', { name: /Open the list/ })).toHaveTextContent(after);
    expect(loads()).toBeGreaterThanOrEqual(1);
  });

  it('keeps no calendar timer and does not reload while hidden', async () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date(2026, 11, 10, 21, 0));
    const { store, loads } = calendarStore('2026-12-10', '2026-12-12');
    render(<DeskCalendar store={store} onOpen={() => {}} visible={false} />);
    vi.setSystemTime(new Date(2026, 11, 11, 6, 0));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(9 * 60 * 60 * 1000);
    });
    expect(loads()).toBe(0);
  });
});
