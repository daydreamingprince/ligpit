import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const made = vi.fn();

class FakeContext {
  state = 'running';
  currentTime = 0;
  sampleRate = 100;
  destination = {};
  constructor() {
    made();
  }
  resume = () => Promise.resolve();
  createBuffer = (_: number, length: number) => ({ getChannelData: () => new Float32Array(length) });
  createBufferSource = () => ({ connect: (to: unknown) => to, start: vi.fn() });
  createBiquadFilter = () => ({ connect: (to: unknown) => to, frequency: {}, Q: {} });
  createGain = () => ({ connect: (to: unknown) => to, gain: { setValueAtTime: vi.fn(), exponentialRampToValueAtTime: vi.fn() } });
  createOscillator = () => ({
    connect: (to: unknown) => to, start: vi.fn(), stop: vi.fn(),
    frequency: { setValueAtTime: vi.fn(), exponentialRampToValueAtTime: vi.fn() },
  });
}

beforeEach(() => {
  vi.useFakeTimers();
  vi.resetModules();
  made.mockClear();
  vi.stubGlobal('AudioContext', FakeContext);
});
afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
  document.body.innerHTML = '';
});

describe('the sound device', () => {
  it('is opened after the first key, not during it, and kept', async () => {
    const { listenForSound, playSound } = await import('./sounds');
    const stop = listenForSound(() => true);
    fireKey();
    expect(made).not.toHaveBeenCalled();
    vi.advanceTimersByTime(200);
    playSound('filed');
    fireKey();
    vi.advanceTimersByTime(200);
    expect(made).toHaveBeenCalledOnce();
    stop();
  });

  it('waits while a paper is in flight', async () => {
    const { listenForSound } = await import('./sounds');
    const stop = listenForSound(() => true);
    document.body.innerHTML = '<div class="ghost"></div>';
    fireKey();
    vi.advanceTimersByTime(400);
    expect(made).not.toHaveBeenCalled();
    document.body.innerHTML = '';
    vi.advanceTimersByTime(200);
    expect(made).toHaveBeenCalledOnce();
    stop();
  });

  it('is never opened with sound off', async () => {
    const { listenForSound } = await import('./sounds');
    const stop = listenForSound(() => false);
    fireKey();
    window.dispatchEvent(new Event('pointerdown'));
    vi.advanceTimersByTime(5000);
    expect(made).not.toHaveBeenCalled();
    stop();
  });
});

const fireKey = () => window.dispatchEvent(new Event('keydown'));
