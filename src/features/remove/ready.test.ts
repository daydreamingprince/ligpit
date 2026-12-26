import { afterEach, describe, expect, it, vi } from 'vitest';
import { canRemove } from './ready';

const computer = (platform: string, userAgent: string) => {
  vi.stubGlobal('navigator', { platform, userAgent });
};

afterEach(() => {
  vi.unstubAllGlobals();
});

describe('offering Remove', () => {
  it('offers it on a Mac and on Windows, and not on another computer', () => {
    computer('MacIntel', 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)');
    expect(canRemove()).toBe(true);

    computer('Win32', 'Mozilla/5.0 (Windows NT 10.0; Win64; x64)');
    expect(canRemove()).toBe(true);

    computer('Linux x86_64', 'Mozilla/5.0 (X11; Linux x86_64)');
    expect(canRemove()).toBe(false);
  });
});
