import { describe, expect, it } from 'vitest';
import { breakable, unbroken } from './breaks';

describe('breaking a file name', () => {
  const name = '2026-11-28_Northlight_power-bill';

  it('keeps a date whole and allows a break after each underscore', () => {
    expect(breakable(name)).toBe('2026-\u206011-\u206028_\u200BNorthlight_\u200Bpower-bill');
  });

  it('gives the typed name back unchanged', () => {
    expect(unbroken(breakable(name))).toBe(name);
  });
});
