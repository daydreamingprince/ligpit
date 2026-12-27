// The one switch, in the app itself.
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { emit } from '@tauri-apps/api/event';
import App from '../../App';
import { installFakeCore } from '../../dev/fakeCore';
import { fake } from '../../dev/papers';

const flag = vi.hoisted(() => ({ on: false }));
vi.mock('./switch', () => ({
  get PHONE_SNAP() {
    return flag.on;
  },
}));

const BUTTON = 'Snap with phone';
const desk = () => screen.findByRole('button', { name: 'Add files' });

async function open() {
  flag.on = true;
  const core = installFakeCore({ inbox: [fake(1, 'warranty')] });
  render(<App />);
  await desk();
  fireEvent.click(screen.getByRole('button', { name: BUTTON }));
  await screen.findByRole('dialog', { name: BUTTON });
  await waitFor(() => expect(core.called('snap_start')).toHaveLength(1));
  return core;
}

afterEach(() => {
  flag.on = false;
});

describe('Phone Snap’s switch', () => {
  it('off, shows no way in and asks the computer to listen on nothing', async () => {
    const core = installFakeCore({ inbox: [fake(1, 'warranty')] });
    render(<App />);
    await desk();
    fireEvent.keyDown(window, { key: 'p' });
    expect(screen.queryByRole('button', { name: BUTTON })).toBeNull();
    expect(screen.queryByRole('dialog')).toBeNull();
    for (const command of ['snap_start', 'snap_report', 'snap_stop']) expect(core.called(command)).toHaveLength(0);
  });

  it('on, keeps the desk out of reach and stops on Done', async () => {
    const core = await open();
    expect(document.querySelector('main')).toHaveAttribute('inert');
    fireEvent.click(screen.getByRole('button', { name: /Done/ }));
    await waitFor(() => expect(core.called('snap_stop')).toHaveLength(1));
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(document.querySelector('main')).not.toHaveAttribute('inert');
  });

  it('on, stops when the app’s window is closed to the tray', async () => {
    const core = await open();
    await emit('window-visibility', false);
    await waitFor(() => expect(core.called('snap_stop')).toHaveLength(1));
    expect(screen.queryByRole('dialog')).toBeNull();
  });

  it('on, stops when the page is hidden and comes back when it is shown', async () => {
    const core = await open();
    const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true);
    try {
      fireEvent(document, new Event('visibilitychange'));
      await waitFor(() => expect(core.called('snap_stop')).toHaveLength(1));
      expect(screen.queryByRole('dialog')).toBeNull();
      await waitFor(() => expect(document.documentElement.dataset.windowHidden).toBe('true'));
      hidden.mockReturnValue(false);
      fireEvent(document, new Event('visibilitychange'));
      await waitFor(() => expect(document.documentElement.dataset.windowHidden).toBeUndefined());
      expect(core.called('snap_stop')).toHaveLength(1);
    } finally {
      hidden.mockRestore();
    }
  });
});
