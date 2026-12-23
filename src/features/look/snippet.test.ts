import { describe, expect, it } from 'vitest';
import { titleParts } from './snippet';

const marked = (title: string, query: string) => titleParts(title, query).filter((p) => p.marked).map((p) => p.text);

describe('words marked in a result title', () => {
  it('ignores accents and case, and marks words that start with what was typed', () => {
    expect(marked('Botika ni Mang Peña, Santo Niño', 'pena NIN')).toEqual(['Peña', 'Niño']);
    expect(marked('Café Señorita', 'cafe')).toEqual(['Café']);
  });

  it('marks nothing before typing, and keeps the title whole', () => {
    expect(marked('Power bill, Northlight', '')).toEqual([]);
    expect(titleParts('Power bill, Northlight', 'bill').map((p) => p.text).join('')).toBe('Power bill, Northlight');
  });
});
