import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { STEPS, resetTextSizeForTests, startTextSize, textSize, textSizeUnsaved } from './textSize';

let stop: () => void = () => {};
const saved: number[] = [];

async function start(stored: unknown = 100, mac = true) {
  mockIPC((cmd, args) => {
    if (cmd === 'get_settings') return { vaultPath: null, mute: false, textSize: stored };
    if (cmd === 'set_text_size') {
      saved.push((args as { textSize: number }).textSize);
      return { vaultPath: null, mute: false, textSize: (args as { textSize: number }).textSize };
    }
  });
  stop = await startTextSize(mac);
}

const press = (init: KeyboardEventInit, target: EventTarget = document.body) => {
  const event = new KeyboardEvent('keydown', { bubbles: true, cancelable: true, ...init });
  target.dispatchEvent(event);
  return event;
};

const root = () => document.documentElement.style.fontSize;
const said = () => document.querySelector('[data-text-size-said]')!.textContent;

afterEach(() => {
  stop();
  resetTextSizeForTests();
  clearMocks();
  saved.length = 0;
  document.body.innerHTML = '';
  vi.useRealTimers();
});

describe('text size', () => {
  it('steps from 100% to 200%', () => {
    expect(STEPS).toEqual([100, 115, 130, 150, 175, 200]);
  });

  it('is in place as soon as it has started', async () => {
    await start(150);
    expect(root()).toBe('150%');
    expect(textSize()).toBe(150);
  });

  it.each([undefined, null, 'big', 90, 1000, 151.5])('takes a stored %s as 100%%', async (stored) => {
    await start(stored);
    expect(textSize()).toBe(100);
    expect(root()).toBe('');
  });

  it('is 100% when the settings cannot be read', async () => {
    mockIPC(() => {
      throw { code: 'settingsUnreadable' };
    });
    stop = await startTextSize(true);
    expect(textSize()).toBe(100);
  });

  it('does not wait for ever for the settings', async () => {
    vi.useFakeTimers();
    mockIPC(() => new Promise(() => {}));
    const started = startTextSize(true);
    await vi.advanceTimersByTimeAsync(2000);
    stop = await started;
    expect(textSize()).toBe(100);
  });

  it.each([
    [{ key: '=' }],
    [{ key: '+', shiftKey: true }],
    [{ key: '+', code: 'NumpadAdd' }],
  ])('grows with Cmd and %o', async (init) => {
    await start();
    const event = press({ ...init, metaKey: true });
    expect(textSize()).toBe(115);
    expect(event.defaultPrevented).toBe(true);
  });

  it('shrinks with Cmd and minus, and returns with Cmd and 0', async () => {
    await start(175);
    press({ key: '-', metaKey: true });
    expect(textSize()).toBe(150);
    press({ key: '-', code: 'NumpadSubtract', metaKey: true });
    expect(textSize()).toBe(130);
    press({ key: '0', code: 'Numpad0', metaKey: true });
    expect(textSize()).toBe(100);
  });

  it('returns to 100% on a French keyboard, where the zero key types a letter', async () => {
    await start(150, false);
    press({ key: 'à', code: 'Digit0', ctrlKey: true });
    expect(textSize()).toBe(100);
  });

  it('uses Ctrl on Windows, and leaves AltGr alone', async () => {
    await start(100, false);
    press({ key: '=', metaKey: true });
    press({ key: '=', ctrlKey: true, altKey: true });
    expect(textSize()).toBe(100);
    press({ key: '=', ctrlKey: true });
    expect(textSize()).toBe(115);
  });

  it('leaves the keys alone without Cmd', async () => {
    await start();
    expect(press({ key: '=' }).defaultPrevented).toBe(false);
    expect(textSize()).toBe(100);
  });

  it('works in a text field, and nothing else hears the key', async () => {
    await start(115);
    const field = document.body.appendChild(document.createElement('input'));
    const heard = vi.fn();
    field.addEventListener('keydown', heard);
    window.addEventListener('keydown', heard);
    press({ key: '0', metaKey: true }, field);
    window.removeEventListener('keydown', heard);
    expect(textSize()).toBe(100);
    expect(heard).not.toHaveBeenCalled();
  });

  it('says the new size, and saves it', async () => {
    await start();
    press({ key: '=', metaKey: true });
    expect(said()).toBe('Text size 115%');
    await vi.waitFor(() => expect(saved).toEqual([115]));
  });

  it('says when it can go no further, and saves nothing', async () => {
    await start(200);
    press({ key: '=', metaKey: true });
    expect(said()).toBe('Text size 200%, the largest');
    press({ key: '0', metaKey: true });
    press({ key: '-', metaKey: true });
    expect(said()).toBe('Text size 100%, the smallest');
    await vi.waitFor(() => expect(saved).toEqual([100]));
  });

  it('says when the size could not be saved', async () => {
    mockIPC((cmd) => {
      if (cmd === 'get_settings') return { textSize: 100 };
      throw { code: 'settingsWriteFailed' };
    });
    stop = await startTextSize(true);
    press({ key: '=', metaKey: true });
    await vi.waitFor(() => expect(said()).toBe('Text size 115%. It couldn’t be saved.'));
    expect(textSize()).toBe(115);
    expect(textSizeUnsaved()).toBe(true);
  });
});
