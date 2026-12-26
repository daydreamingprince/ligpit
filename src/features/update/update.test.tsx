import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { vi } from 'vitest';
import { AboutUpdates } from './AboutUpdates';
import { pretendSource } from './pretend';
import { next, START, type UpdateAction } from './state';
import { DONE_MS, UpdateSlip } from './UpdateSlip';

afterEach(cleanup);

describe('updates', () => {
  it('asks once, never on the first run or during a filing, and stays off unless told yes', () => {
    expect(next(START, { type: 'ask', firstRun: true, filing: false })).toBe(START);
    expect(next(START, { type: 'ask', firstRun: false, filing: true })).toBe(START);
    const asked = next(START, { type: 'ask', firstRun: false, filing: false });
    expect(asked.checking).toBe(false);
    const no = next(asked, { type: 'answer', yes: false });
    expect(no.checking).toBe(false);
    expect(next(no, { type: 'ask', firstRun: false, filing: false })).toBe(no);
  });

  it('goes back to ready after Stop, and keeps a restart waiting while papers are busy', () => {
    const source = pretendSource({ phase: { kind: 'available', version: '0.3', aside: false } });
    source.send({ type: 'download' });
    source.send({ type: 'stop' });
    expect(source.getState().phase).toEqual({ kind: 'available', version: '0.3', aside: false });
    source.send({ type: 'download' });
    source.tell({ type: 'downloaded' });
    source.tell({ type: 'papers', busy: true });
    source.send({ type: 'restart' });
    expect(source.getState()).toMatchObject({ papersBusy: true, phase: { kind: 'ready', choice: 'restart' } });
  });

  it('puts the slip aside on Escape and brings it back, saying each change', async () => {
    const source = pretendSource({ phase: { kind: 'available', version: '0.3', aside: false } });
    render(<UpdateSlip source={source} onSeeNews={() => {}} windows={false} />);
    expect(screen.getByRole('status')).toHaveTextContent('Ligpit 0.3 is ready.');
    await act(async () => void fireEvent.keyDown(screen.getByRole('button', { name: 'Update' }), { key: 'Escape' }));
    expect(screen.getByRole('status')).toHaveTextContent('Update put aside.');
    fireEvent.click(screen.getByRole('button', { name: 'Ligpit 0.3 is ready. Show it.' }));
    expect(screen.getByRole('button', { name: 'Update' })).toBeInTheDocument();
  });

  it('says where a save or install failed, and never calls a folder error a bad check', () => {
    const storage = pretendSource({ phase: { kind: 'failed', version: '0.3', why: 'storage', aside: false } });
    const first = render(<UpdateSlip source={storage} onSeeNews={() => {}} windows={false} />);
    expect(screen.getByRole('heading', { name: 'Ligpit couldn’t save the update' })).toBeInTheDocument();
    expect(screen.queryByText(/did not pass its check/i)).toBeNull();
    expect(screen.queryByText(/disk is full/i)).toBeNull();
    first.unmount();

    const install = pretendSource({ phase: { kind: 'failed', version: '0.3', why: 'installFailed', aside: false } });
    render(<UpdateSlip source={install} onSeeNews={() => {}} windows={false} />);
    expect(screen.getByRole('heading', { name: 'Ligpit couldn’t install the update' })).toBeInTheDocument();
    expect(screen.getByText('Ligpit is still working with your papers. Nothing on your computer has changed.')).toBeInTheDocument();
    expect(screen.queryByText(/did not pass its check/i)).toBeNull();
  });


  it('says an updated copy could not open again, with only Later putting the slip away completely', async () => {
    const source = pretendSource({ phase: { kind: 'failed', version: '0.3', why: 'openFailed', aside: false } });
    render(<UpdateSlip source={source} onSeeNews={() => {}} windows={false} />);
    expect(screen.getByRole('heading', { name: 'Ligpit was updated, but couldn’t open itself again' })).toBeInTheDocument();
    expect(screen.getByText('Close Ligpit and open it again.')).toBeInTheDocument();
    expect(screen.queryByText(/Nothing on your computer has changed/)).toBeNull();
    expect(screen.getByRole('status')).toHaveTextContent('Ligpit was updated, but couldn’t open itself again. Close Ligpit and open it again.');
    expect(screen.getByRole('status').textContent).not.toMatch(/Nothing on your computer has changed/);
    expect(screen.getByRole('button', { name: 'Later' })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /Try again|Download again|Open the download page/ })).toBeNull();

    await act(async () => void fireEvent.click(screen.getByRole('button', { name: 'Later' })));
    expect(source.getState().phase).toEqual({ kind: 'idle' });
    expect(screen.queryByRole('heading', { name: 'Ligpit was updated, but couldn’t open itself again' })).toBeNull();
    expect(screen.queryByText(/not downloaded/)).toBeNull();
    expect(screen.getByRole('status')).toHaveTextContent('');
  });

  it('never shows a not-downloaded put-aside slip for an updated copy that could not open', () => {
    const source = pretendSource({ phase: { kind: 'failed', version: '0.3', why: 'openFailed', aside: true } });
    render(<UpdateSlip source={source} onSeeNews={() => {}} windows={false} />);
    expect(screen.queryByText(/not downloaded/)).toBeNull();
    expect(screen.getByRole('status')).toHaveTextContent('');
    expect(screen.queryByRole('region', { name: 'Ligpit update' })).toBeNull();
  });

  it('shows the no-update slip with the newest-version line and a look-again button', () => {
    const source = pretendSource({ phase: { kind: 'failed', version: '0.3', why: 'noUpdate', aside: false } });
    render(<UpdateSlip source={source} onSeeNews={() => {}} windows={false} />);
    expect(screen.getByRole('heading', { name: 'There is no update to get' })).toBeInTheDocument();
    expect(screen.getByText('You have the newest version. Nothing on your computer has changed.')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Look again' })).toBeInTheDocument();
  });

  it('says when Ligpit asks GitHub, keeps the paper sentence, and does not blame the internet for a failed look', () => {
    const asking = pretendSource({ phase: { kind: 'ask' } });
    const ask = render(<UpdateSlip source={asking} onSeeNews={() => {}} windows={false} />);
    expect(screen.getByText('Once a day, Ligpit asks GitHub if there is a newer one. It sends nothing about your papers.')).toBeInTheDocument();
    ask.unmount();

    const checking = pretendSource({ checking: true, asked: true });
    const on = render(<AboutUpdates source={checking} />);
    expect(screen.getByText('Once a day, Ligpit asks GitHub if there is a newer one. It sends nothing about your papers.')).toBeInTheDocument();
    on.unmount();

    const offSource = pretendSource({ checking: false, asked: true });
    const off = render(<AboutUpdates source={offSource} />);
    expect(screen.getByText('Off. Ligpit asks GitHub only when you turn this on or press Check now.')).toBeInTheDocument();
    off.unmount();

    const failed = pretendSource({ checking: true, phase: { kind: 'failed', version: '0.3', why: 'offline', aside: false } });
    const slip = render(<UpdateSlip source={failed} onSeeNews={() => {}} windows={false} />);
    expect(screen.getByRole('heading', { name: 'Couldn’t reach GitHub' })).toBeInTheDocument();
    slip.unmount();

    const look = pretendSource({ checking: true, asked: true, look: 'noInternet' });
    render(<AboutUpdates source={look} />);
    expect(screen.getByText('Ligpit couldn’t reach GitHub. Try again later.')).toBeInTheDocument();
    expect(screen.queryByText(/no internet/i)).toBeNull();
  });

  it('lets Check now ask once while checking is off without turning checking on', () => {
    const actions: UpdateAction[] = [];
    const base = pretendSource({ checking: false, asked: true });
    const source = {
      ...base,
      send: (action: UpdateAction) => {
        actions.push(action);
        base.send(action);
      },
    };
    render(<AboutUpdates source={source} />);
    fireEvent.click(screen.getByRole('button', { name: 'Check now' }));
    expect(actions).toEqual([{ type: 'checkNow' }]);
    expect(source.getState().checking).toBe(false);
  });

  it('does not call an update ready in About while it is downloading or after a failed download', () => {
    for (const phase of [
      { kind: 'downloading' as const, version: '0.3', received: 1, total: null },
      { kind: 'failed' as const, version: '0.3', why: 'offline' as const, aside: false },
    ]) {
      const source = pretendSource({ phase });
      const view = render(<AboutUpdates source={source} />);
      expect(screen.getByRole('status').textContent).not.toMatch(/is ready/);
      view.unmount();
    }
    const ready = pretendSource({ phase: { kind: 'ready', version: '0.3', choice: 'none' } });
    render(<AboutUpdates source={ready} />);
    expect(screen.getByRole('status')).toHaveTextContent('Ligpit 0.3 is ready. It is on your desk.');
  });

  it('shows nothing while the window is hidden and starts the Updated to stamp only when shown', async () => {
    vi.useFakeTimers();
    try {
      const source = pretendSource({ phase: { kind: 'done', version: '0.3', date: '2026-12-25' } });
      const props = { source, onSeeNews: () => {}, windows: false };
      const hiddenProps = { ...props, visible: false };
      const { container, rerender } = render(<UpdateSlip {...hiddenProps} />);
      expect(container.querySelector('.upd')).toBeNull();
      expect(container.textContent).not.toContain('Updated to 0.3');
      await act(async () => {
        await vi.advanceTimersByTimeAsync(DONE_MS + 1000);
      });
      expect(source.getState().phase).toEqual({ kind: 'done', version: '0.3', date: '2026-12-25' });
      rerender(<UpdateSlip {...props} visible={true} />);
      expect(screen.getByText('Updated to 0.3')).toBeInTheDocument();
      await act(async () => {
        await vi.advanceTimersByTimeAsync(DONE_MS + 10);
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(400);
      });
      expect(source.getState().phase.kind).toBe('idle');
    } finally {
      vi.useRealTimers();
    }
  });
});
