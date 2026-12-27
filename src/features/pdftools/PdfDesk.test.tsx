import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { LOSSES, REFUSALS, refusalCode, type Loss, type PdfCore, type SavePdfs } from './core';
import { PdfDesk } from './PdfDesk';

// Pages are not drawn here: the image never arrives.
const core = (savePdfs: SavePdfs, { folder = 'Bills/2026', losses = [] as Loss[], pages = 2 } = {}): PdfCore => ({
  listPdfs: async () => [{ id: 'a', name: 'bill.pdf', folder, pages, locked: false }],
  openPdf: async () => ({ pages: Array.from({ length: pages }, (_, index) => ({ paper: 'a', index, damaged: false })), losses }),
  pageImage: () => new Promise<ArrayBuffer>(() => {}),
  closePdfs: async () => {},
  savePdfs,
});
const saved = async () => ['bill_copy.pdf'];
const refusing = (code: string) => async () => Promise.reject({ code });

beforeEach(() => vi.stubGlobal('IntersectionObserver', class { observe() {} disconnect() {} }));
afterEach(() => { cleanup(); vi.unstubAllGlobals(); });

const save = () => screen.findByRole('button', { name: 'Save as a new file' });

test('a save can be cancelled, and only one runs at a time', async () => {
  const savePdfs = vi.fn<SavePdfs>((_, job) => new Promise((_done, stop) => job!.signal.addEventListener('abort', () => stop({ code: 'cancelled' }))));
  render(<PdfDesk core={core(savePdfs)} start={['a']} />);
  const button = await save();
  fireEvent.click(button);
  fireEvent.click(button);
  expect(savePdfs).toHaveBeenCalledTimes(1);
  expect(screen.getByRole<HTMLButtonElement>('button', { name: /Turn left/ }).disabled).toBe(true);
  fireEvent.click(screen.getByRole('button', { name: /Cancel/ }));
  expect((await screen.findByRole('alert')).textContent).toBe(REFUSALS.cancelled);
  await save();
});

test('a full disk and an unknown failure say what happened', async () => {
  for (const [code, words] of [['diskFull', REFUSALS.diskFull], ['somethingElse', REFUSALS.saveFailed]] as const) {
    render(<PdfDesk core={core(refusing(code))} start={['a']} />);
    fireEvent.click(await save());
    expect((await screen.findByRole('alert')).textContent).toBe(words);
    cleanup();
  }
});

test('an unsafe removal and a missing page show their own words', async () => {
  expect(REFUSALS.cannotRemoveSafely).toBe('Ligpit cannot remove pages from this PDF safely. Nothing was saved. Your PDF has not changed.');
  expect(REFUSALS.pageOutOfRange).toBe("This page isn't in the file.");
  for (const [code, words] of [['cannotRemoveSafely', REFUSALS.cannotRemoveSafely], ['pageOutOfRange', REFUSALS.pageOutOfRange]] as const) {
    render(<PdfDesk core={core(refusing(code))} start={['a']} />);
    fireEvent.click(await save());
    expect((await screen.findByRole('alert')).textContent).toBe(words);
    cleanup();
  }
});

test('a file from the Inbox is said to be on the desk', async () => {
  render(<PdfDesk core={core(saved, { folder: 'Inbox' })} start={['a']} />);
  fireEvent.click(await save());
  expect(await screen.findByText('Saved the new file on your desk')).toBeTruthy();
});

test('only what the file really has is listed as lost', async () => {
  render(<PdfDesk core={core(saved, { losses: ['bookmarks', 'notes'] })} start={['a']} />);
  await save();
  const items = screen.getByRole('heading', { name: 'What the new file will not have' }).parentElement!.querySelectorAll('li');
  expect([...items].map((li) => li.textContent)).toEqual([LOSSES.notes, LOSSES.bookmarks]);
});

test('a paper with nothing to lose is shown no list', async () => {
  render(<PdfDesk core={core(saved)} start={['a']} />);
  await save();
  expect(screen.queryByText(/will not have/)).toBeNull();
});

test('a refused removal says what to do, and putting the pages together clears it', async () => {
  render(<PdfDesk core={core(refusing('removedContentRemains'), { pages: 3 })} start={['a']} />);
  await save();
  fireEvent.click(screen.getByRole('button', { name: /^Remove Del/ }));
  fireEvent.click(await save());
  const alert = await screen.findByRole('alert');
  expect(alert.textContent).toContain('Your original has not changed.');
  expect(alert.textContent).not.toMatch(/safe|secure/i);
  fireEvent.click(screen.getByRole('button', { name: 'Put the pages back together' }));
  expect(screen.queryByRole('alert')).toBeNull();
  expect(screen.getByRole('button', { name: /Page 3 of 3/ })).toBeTruthy();
});

test('a moved file sends the person back to choose again', async () => {
  render(<PdfDesk core={core(refusing('fileMoved'))} start={['a']} />);
  fireEvent.click(await save());
  fireEvent.click(await screen.findByRole('button', { name: 'Choose the papers again' }));
  expect(await screen.findByRole('heading', { name: 'Which papers?' })).toBeTruthy();
});

test('a paper that cannot be opened says why on the choosing screen', async () => {
  render(<PdfDesk core={{ ...core(saved), openPdf: async () => Promise.reject({ code: 'pdfUnreadable' }) }} />);
  fireEvent.click(await screen.findByRole('button', { name: /bill/ }));
  fireEvent.click(screen.getByRole('button', { name: 'Lay out the pages' }));
  expect((await screen.findByRole('alert')).textContent).toBe(REFUSALS.pdfUnreadable);
});

test('2,000 pages draw only the first screenful, and End reaches the last', async () => {
  render(<PdfDesk core={core(saved, { pages: 2000 })} start={['a']} />);
  await save();
  expect(document.querySelectorAll('[data-at]').length).toBeLessThan(100);
  const first = document.querySelector<HTMLElement>('[data-at="0"]')!;
  fireEvent.keyDown(first, { key: 'End' });
  expect(await screen.findByText('Page 2,000', { selector: 'strong' })).toBeTruthy();
});

test('a core that cannot save offers no save button', async () => {
  const { savePdfs: _save, ...read } = core(saved);
  render(<PdfDesk core={read} start={['a']} />);
  await screen.findByRole('button', { name: /Turn left/ });
  expect(screen.queryByRole('button', { name: /Save/ })).toBeNull();
});

test('opened papers are closed when the papers are chosen again and when the screen closes', async () => {
  const closePdfs = vi.fn(async () => {});
  const savePdfs = vi.fn<SavePdfs>(async () => Promise.reject({ code: 'fileMoved' }));
  const view = render(<PdfDesk core={{ ...core(savePdfs), closePdfs }} start={['a']} />);
  fireEvent.click(await save());
  fireEvent.click(await screen.findByRole('button', { name: 'Choose the papers again' }));
  expect(await screen.findByRole('heading', { name: 'Which papers?' })).toBeTruthy();
  expect(closePdfs).toHaveBeenCalledWith(['a']);

  closePdfs.mockClear();
  fireEvent.click(await screen.findByRole('button', { name: /bill/ }));
  fireEvent.click(screen.getByRole('button', { name: 'Lay out the pages' }));
  await screen.findByRole('button', { name: /Turn left/ });
  fireEvent.click(screen.getByRole('button', { name: 'Choose other papers' }));
  expect(closePdfs).toHaveBeenCalledWith(['a']);

  closePdfs.mockClear();
  fireEvent.click(screen.getByRole('button', { name: 'Lay out the pages' }));
  await screen.findByRole('button', { name: /Turn left/ });
  view.unmount();
  expect(closePdfs).toHaveBeenCalledWith(['a']);
});

test('the choosing screen does not ask for page pictures before a paper is open', async () => {
  const pageImage = vi.fn(async () => new ArrayBuffer(0));
  const base = core(saved);
  render(<PdfDesk core={{ ...base, pageImage }} />);
  await screen.findByRole('button', { name: /bill/ });
  expect(document.querySelector('.pdf-papers canvas')).toBeNull();
  expect(pageImage).not.toHaveBeenCalled();
});


test('page counts come for visible rows only, in small groups, and stop when the screen closes', async () => {
  const observers: { callback: IntersectionObserverCallback; targets: Element[] }[] = [];
  vi.stubGlobal('IntersectionObserver', class {
    targets: Element[] = [];
    constructor(private callback: IntersectionObserverCallback) { observers.push({ callback, targets: this.targets }); }
    observe(el: Element) { this.targets.push(el); }
    disconnect() {}
  });
  const listPdfs = async () => Array.from({ length: 30 }, (_, i) => ({ id: String(i), name: `paper-${i}.pdf`, folder: 'Inbox', pages: null, locked: false }));
  let release!: (value: { id: string; pages: number | null; locked: boolean }[]) => void;
  const paperStates = vi.fn((ids: string[]) => new Promise<{ id: string; pages: number | null; locked: boolean }[]>((done) => { release = done; }));
  const view = render(<PdfDesk core={{ ...core(saved), listPdfs, paperStates }} />);
  await screen.findByRole('button', { name: /paper-0/ });
  const row = screen.getByRole('button', { name: /paper-0/ });
  expect(row.querySelector('.pdf-note')?.textContent).toBe('');
  const all = observers.at(-1)!.targets;
  act(() => observers.at(-1)!.callback(all.map((target) => ({ target, isIntersecting: true } as IntersectionObserverEntry)), null as unknown as IntersectionObserver));
  await waitFor(() => expect(paperStates).toHaveBeenCalledTimes(1));
  const first = paperStates.mock.calls[0]![0];
  expect(first.length).toBeLessThanOrEqual(8);
  expect(first[0]).toBe('0');
  await act(async () => release(first.map((id, i) => ({ id, pages: i === 0 ? 3 : null, locked: i === 1 }))));
  await waitFor(() => expect(paperStates.mock.calls.length).toBeGreaterThan(1));
  expect(paperStates.mock.calls[1]![0]).not.toContain(first[0]);
  expect(await screen.findByText('3 pages')).toBeTruthy();
  view.unmount();
  const called = paperStates.mock.calls.length;
  await act(async () => release([]));
  expect(paperStates.mock.calls.length).toBe(called);
});

test('unknown codes are read as the fallback', () => {
  expect(refusalCode(new Error('no'), 'saveFailed')).toBe('saveFailed');
  expect(refusalCode({ code: 'toString' }, 'saveFailed')).toBe('saveFailed');
});
