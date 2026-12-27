import { act, fireEvent, render, screen } from '@testing-library/react';
import type { SnapReport } from '../../lib/ipc';
import { ASK_EVERY_MS, modulesOf, SnapPanel, type SnapServer } from './SnapPanel';

const SVG = '<svg viewBox="0 0 3 3"><rect width="3" height="3" fill="#fff"/><path d="M0 0h1v1h-1zM2 1h1v1h-1z" fill="#000"/></svg>';
const quiet: SnapReport = { active: true, paired: false, receiving: null, refused: null, names: [] };

/** A receiver that says whatever the test sets. */
function pretend(start?: () => Promise<{ qrSvg: string }>) {
  const calls: string[] = [];
  const now = { report: quiet };
  const server: SnapServer = {
    start: () => {
      calls.push('start');
      return start ? start() : Promise.resolve({ qrSvg: SVG });
    },
    report: async () => now.report,
    stop: async () => void calls.push('stop'),
  };
  return { server, calls, now };
}

const tick = (ms = ASK_EVERY_MS) => act(() => vi.advanceTimersByTimeAsync(ms));
const said = () => screen.getByRole('status').textContent;

beforeEach(() => vi.useFakeTimers());
afterEach(() => vi.useRealTimers());

const show = (server: SnapServer) => {
  const calls = { onClose: vi.fn(), onArrived: vi.fn() };
  const view = render(<SnapPanel server={server} mac {...calls} />);
  return { ...calls, view };
};

describe('the Phone Snap window joined to the receiver', () => {
  it('reads the squares out of the drawn code', () => {
    expect(modulesOf(SVG)).toEqual([[true, false, false], [false, false, true], [false, false, false]]);
    expect(modulesOf('<svg/>')).toBeNull();
  });

  it('starts on opening and follows the phone through several photos', async () => {
    const { server, calls, now } = pretend();
    const { onArrived } = show(server);
    await tick(0);
    expect(calls).toEqual(['start']);
    expect(said()).toBe('Waiting for your phone…');

    now.report = { ...quiet, paired: true };
    await tick();
    expect(said()).toBe('Your phone is connected. Take a photo.');

    now.report = { ...quiet, paired: true, receiving: 0.5 };
    await tick();
    expect(said()).toBe('A photo is coming in…');

    now.report = { ...quiet, paired: true, names: ['one.jpg'] };
    await tick();
    now.report = { ...quiet, paired: true, names: ['one.jpg', 'two.jpg'] };
    await tick();
    await tick();
    expect(said()).toBe('2 photos arrived. They are waiting on your desk.');
    expect(screen.getByText('two.jpg')).toBeInTheDocument();
    expect(onArrived).toHaveBeenCalledTimes(2);

    now.report = { ...now.report, refused: 'notPicture' };
    await tick();
    expect(said()).toContain('was not a picture');
  });

  it('stops on Done, on Escape and when it goes away, and not before', async () => {
    const { server, calls } = pretend();
    const { onClose, view } = show(server);
    await tick(0);
    fireEvent.click(screen.getByRole('button', { name: /Done/ }));
    fireEvent.keyDown(screen.getByRole('dialog'), { key: 'Escape' });
    expect(onClose).toHaveBeenCalledTimes(2);
    expect(calls).toEqual(['start']);
    view.unmount();
    await tick(0);
    expect(calls).toEqual(['start', 'stop']);
  });

  it('stops a server that was still starting when the window closed', async () => {
    let ready = (_: { qrSvg: string }) => {};
    const { server, calls } = pretend(() => new Promise((done) => (ready = done)));
    const { view } = show(server);
    await tick(0);
    view.unmount();
    await tick(0);
    expect(calls).toEqual(['start']);
    await act(async () => ready({ qrSvg: SVG }));
    await tick(0);
    expect(calls).toEqual(['start', 'stop']);
  });

  it('says when the code has expired, stops, and makes a new one', async () => {
    const { server, calls, now } = pretend();
    show(server);
    await tick(0);
    now.report = { ...quiet, names: ['one.jpg'] };
    await tick();
    now.report = { ...quiet, active: false };
    await tick();
    expect(said()).toBe('This code has expired.');
    expect(screen.getByText('one.jpg')).toBeInTheDocument();
    expect(calls).toEqual(['start', 'stop']);
    now.report = quiet;
    fireEvent.click(screen.getByRole('button', { name: 'Make a new code' }));
    await tick(0);
    expect(calls.filter((call) => call === 'start')).toHaveLength(2);
    expect(screen.getByText('one.jpg')).toBeInTheDocument();
  });

  it.each([
    ['noNetwork', 'find a home network'],
    ['snapFailed', 'couldn’t start'],
  ])('says so when starting fails with %s, and tries again', async (code, words) => {
    let fail = true;
    const { server, calls } = pretend(() => (fail ? Promise.reject({ code }) : Promise.resolve({ qrSvg: SVG })));
    show(server);
    await tick(0);
    expect(said()).toContain(words);
    fail = false;
    fireEvent.click(screen.getByRole('button', { name: 'Try again' }));
    await tick(0);
    expect(said()).toBe('Waiting for your phone…');
    expect(calls.filter((call) => call === 'start')).toHaveLength(2);
  });
});
