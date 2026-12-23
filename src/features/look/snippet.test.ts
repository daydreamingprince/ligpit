import { describe, expect, it } from 'vitest';
import { dateIn, titleParts } from './snippet';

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

describe('a date typed into search', () => {
  it('reads days, months and years in the form file names start with', () => {
    for (const typed of ['14 Mar 2024', 'March 14, 2024', '2024-3-14']) expect(dateIn(typed)?.iso).toBe('2024-03-14');
    for (const typed of ['March 2024', 'mar 2024', '2024-03']) expect(dateIn(typed)).toEqual({ iso: '2024-03', label: 'Mar 2024' });
    expect(dateIn('Sept 2024')?.iso).toBe('2024-09');
    expect(dateIn('2024')?.iso).toBe('2024');
  });

  it('leaves other words and all-number days alone', () => {
    for (const typed of ['Marble 2024', '14/03/2024', '4801', '2024-13', 'kettle']) expect(dateIn(typed)).toBeNull();
  });
});
