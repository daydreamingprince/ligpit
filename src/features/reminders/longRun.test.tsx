import { act, cleanup, render, screen, waitFor } from '@testing-library/react';
import { clearMocks } from '@tauri-apps/api/mocks';
import { afterEach, describe, expect, it, vi } from 'vitest';
import App from '../../App';
import { installFakeCore } from '../../dev/fakeCore';
import { fake } from '../../dev/papers';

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
});
