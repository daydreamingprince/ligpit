// Money, Phone Snap and PDF pages together, with the two switches on for this test only.
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { clearMocks } from '@tauri-apps/api/mocks';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';

vi.mock('./switch', () => ({ PHONE_SNAP: true }));
vi.mock('../pdftools/switch', () => ({ PDF_PAGES: true }));

import App from '../../App';
import { installFakeCore, type Scenario } from '../../dev/fakeCore';
import { fake } from '../../dev/papers';

const BUTTON = 'Snap with phone';

const pause = () => act(async () => { await new Promise((done) => setTimeout(done, 20)); });

const withMoney = (): Scenario => ({
  inbox: [fake(1, 'warranty'), fake(7, 'bill', { date: '2026-12-05', store: 'Which Way', item: 'water' })],
  book: {
    today: '2026-12-23',
    papers: [{
      id: 7, date: '2026-12-05', store: 'Which Way', item: 'water', type: 'Utilities', docKind: 'bill',
      drawer: 'Bills', totalMinor: '1000', currency: 'PHP', moneyDirection: 'out', amountNeedsCheck: false,
    }],
    doubles: [],
    problems: [],
  },
});

beforeEach(() => {
  vi.stubGlobal('IntersectionObserver', class { observe() {} disconnect() {} });
});

afterEach(() => {
  cleanup();
  clearMocks();
  vi.unstubAllGlobals();
});

async function openApp(scenario: Scenario = { inbox: [fake(1, 'warranty')] }) {
  const core = installFakeCore(scenario);
  render(<App />);
  await screen.findByRole('button', { name: /File it/ });
  return core;
}

async function openSnap() {
  const core = await openApp();
  fireEvent.click(screen.getByRole('button', { name: BUTTON }));
  await screen.findByRole('dialog', { name: BUTTON });
  await waitFor(() => expect(core.called('snap_start')).toHaveLength(1));
  return core;
}

async function openMoney(core: Awaited<ReturnType<typeof openApp>>) {
  fireEvent.click(screen.getByRole('button', { name: 'Money' }));
  await waitFor(() => expect(document.querySelector('.money.mp')).not.toBeNull());
  return core;
}

test('opening PDF pages closes Phone Snap for good and stops it once', async () => {
  const core = await openSnap();
  // The desk is behind the dialog and inert to the pointer. This reaches the handler as a
  // future caller would, to show whether a stale Phone Snap would come back after PDF pages.
  fireEvent.click(screen.getByRole('button', { name: 'PDF pages' }));
  await screen.findByRole('heading', { name: 'PDF pages' });
  expect(screen.queryByRole('dialog', { name: BUTTON })).toBeNull();
  await waitFor(() => expect(core.called('snap_stop')).toHaveLength(1));

  fireEvent.click(screen.getByRole('button', { name: /Back to desk/ }));
  await screen.findByRole('button', { name: /File it/ });
  await waitFor(() => expect(document.querySelector('.win')).toHaveFocus());
  expect(screen.queryByRole('dialog', { name: BUTTON })).toBeNull();
  expect(screen.queryByRole('heading', { name: 'PDF pages' })).toBeNull();
  await act(async () => { await new Promise((done) => setTimeout(done, 20)); });
  expect(screen.queryByRole('dialog', { name: BUTTON })).toBeNull();
  expect(core.called('snap_start')).toHaveLength(1);
  expect(core.called('snap_stop')).toHaveLength(1);
});

test('with Phone Snap open, shortcuts do nothing to the desk behind it or open PDF pages', async () => {
  const core = await openSnap();
  const deskKeys: Partial<KeyboardEventInit>[] = [
    { key: 'k', metaKey: true },
    { key: 'o', metaKey: true },
    { key: 'm' },
    { key: ' ' },
    { key: 'Enter' },
    { key: '3' },
    { key: 'q' },
    { key: 'u' },
  ];
  for (const init of deskKeys) fireEvent.keyDown(window, init);

  await act(async () => { await new Promise((done) => setTimeout(done, 20)); });
  expect(screen.queryByRole('dialog', { name: 'Search' })).toBeNull();
  expect(screen.queryByRole('heading', { name: 'PDF pages' })).toBeNull();
  expect(screen.queryByRole('heading', { name: 'QR codes' })).toBeNull();
  expect(screen.queryByRole('heading', { name: /Coming Up/ })).toBeNull();
  expect(core.called('plugin:dialog|open')).toEqual([]);
  expect(core.called('set_mute')).toEqual([]);
  expect(core.called('file_file')).toEqual([]);
  expect(core.called('list_pdfs')).toEqual([]);
  expect(core.filed).toEqual([]);
  expect(screen.getByRole('dialog', { name: BUTTON })).toBeInTheDocument();
});

test('opening Phone Snap from Money closes Money and leaves no Money key listening behind', async () => {
  const core = await openApp(withMoney());
  await openMoney(core);
  expect(core.called('money_book')).toHaveLength(1);

  fireEvent.click(screen.getByRole('button', { name: BUTTON }));
  await screen.findByRole('dialog', { name: BUTTON });
  await waitFor(() => expect(core.called('snap_start')).toHaveLength(1));
  expect(document.querySelector('.money')).toBeNull();

  // Money's own keys, including its window-capture commands, must find nothing.
  for (const init of [
    { key: 'z', metaKey: true }, { key: 'p', metaKey: true },
    { key: 'y' }, { key: 'i' }, { key: 'h' }, { key: 's' },
    { key: 'ArrowLeft' }, { key: 'ArrowRight' }, { key: 't' },
  ] as Partial<KeyboardEventInit>[]) fireEvent.keyDown(window, init);
  await pause();
  expect(core.called('money_print')).toEqual([]);
  expect(core.called('money_undo')).toEqual([]);
  expect(core.called('money_book')).toHaveLength(1);
  expect(document.querySelector('.money')).toBeNull();
  expect(screen.getByRole('dialog', { name: BUTTON })).toBeInTheDocument();

  fireEvent.keyDown(document.activeElement ?? window, { key: 'Escape' });
  await waitFor(() => expect(screen.queryByRole('dialog', { name: BUTTON })).toBeNull());
  await waitFor(() => expect(core.called('snap_stop')).toHaveLength(1));
  await waitFor(() => expect(screen.getByRole('button', { name: BUTTON })).toHaveFocus());
  await pause();
  expect(document.querySelector('.money')).toBeNull();
  expect(screen.queryByRole('dialog', { name: BUTTON })).toBeNull();
  expect(core.called('snap_start')).toHaveLength(1);
});

test('T does not open Money behind Phone Snap, and opening Money closes Phone Snap once', async () => {
  const core = await openSnap();
  fireEvent.keyDown(window, { key: 't' });
  await pause();
  expect(document.querySelector('.money')).toBeNull();
  expect(core.called('money_book')).toEqual([]);
  expect(core.called('snap_stop')).toEqual([]);
  expect(screen.getByRole('dialog', { name: BUTTON })).toBeInTheDocument();

  // Opening Money behind the dialog (as a future caller) closes Phone Snap first.
  fireEvent.click(screen.getByRole('button', { name: 'Money' }));
  await waitFor(() => expect(document.querySelector('.money.mp')).not.toBeNull());
  expect(screen.queryByRole('dialog', { name: BUTTON })).toBeNull();
  await waitFor(() => expect(core.called('snap_stop')).toHaveLength(1));
  await waitFor(() => expect(document.querySelector('.money.mp')!.contains(document.activeElement)).toBe(true));

  fireEvent.keyDown(document.activeElement ?? window, { key: 'Escape' });
  await waitFor(() => expect(document.querySelector('.money')).toBeNull());
  await waitFor(() => expect(document.querySelector('.win')).toHaveFocus());
  await pause();
  expect(screen.queryByRole('dialog', { name: BUTTON })).toBeNull();
  expect(core.called('snap_start')).toHaveLength(1);
  expect(core.called('snap_stop')).toHaveLength(1);
});

test('with Money open, keys act on Money only and Escape returns focus to its entry', async () => {
  const core = await openApp(withMoney());
  const entry = screen.getByRole('button', { name: 'Money' });
  entry.focus();
  fireEvent.click(entry);
  await waitFor(() => expect(document.querySelector('.money.mp')).not.toBeNull());
  await waitFor(() => expect(document.querySelector('.money.mp')!.contains(document.activeElement)).toBe(true));

  expect(screen.getByRole('button', { name: 'Year' })).toHaveAttribute('aria-pressed', 'false');
  fireEvent.keyDown(document.activeElement ?? window, { key: 'y' });
  await waitFor(() => expect(screen.getByRole('button', { name: 'Year' })).toHaveAttribute('aria-pressed', 'true'));

  for (const key of ['r', 'Enter', ' ', '3']) fireEvent.keyDown(document.activeElement ?? window, { key });
  await pause();
  expect(core.filed).toEqual([]);
  expect(core.called('file_file')).toEqual([]);
  expect(core.called('remove_check')).toEqual([]);
  expect(screen.queryByRole('alertdialog')).toBeNull();
  expect(screen.queryByRole('dialog')).toBeNull();
  expect(document.querySelector('.money.mp')).not.toBeNull();

  fireEvent.keyDown(document.activeElement ?? window, { key: 'Escape' });
  await waitFor(() => expect(document.querySelector('.money')).toBeNull());
  await waitFor(() => expect(entry).toHaveFocus());
  expect(screen.queryByRole('dialog')).toBeNull();
});

test('opening PDF pages from a paper over Money closes Money and keys stay on PDF pages', async () => {
  const core = await openApp(withMoney());
  await openMoney(core);
  fireEvent.click(await screen.findByRole('button', { name: /Which Way.*Show the paper/ }));
  fireEvent.click(await screen.findByRole('button', { name: /^Look closer at Which Way/ }));
  const dialog = await screen.findByRole('dialog');
  fireEvent.click(await within(dialog).findByRole('button', { name: 'PDF pages' }));
  await screen.findByRole('heading', { name: 'PDF pages' });
  await screen.findByRole('button', { name: /Turn left/ });
  expect(screen.queryByRole('dialog')).toBeNull();
  expect(document.querySelector('.money')).toBeNull();
  expect(screen.queryByRole('button', { name: BUTTON })).toBeNull();
  expect(core.called('snap_start')).toEqual([]);

  const pdfWin = () => document.querySelector<HTMLElement>('.win.pdf')!;
  for (const init of [{ key: 't' }, { key: 'z', metaKey: true }, { key: 'p', metaKey: true }, { key: 'y' }, { key: 'i' }, { key: 'h' }] as Partial<KeyboardEventInit>[]) {
    fireEvent.keyDown(pdfWin(), init);
  }
  await pause();
  expect(document.querySelector('.money')).toBeNull();
  expect(core.called('money_book')).toHaveLength(1);
  expect(core.called('money_print')).toEqual([]);
  expect(core.called('money_undo')).toEqual([]);

  // PDF pages' own keys act on the front screen.
  fireEvent.keyDown(pdfWin(), { key: 'r' });
  await waitFor(() => expect(document.querySelector('.pdf-sheet')?.getAttribute('aria-label')).toMatch(/turned 90 degrees/));

  fireEvent.keyDown(pdfWin(), { key: 'Escape' });
  await screen.findByRole('heading', { name: 'Which papers?' });
  expect(screen.getByRole('heading', { name: 'PDF pages' })).toBeInTheDocument();
  expect(document.querySelector('.money')).toBeNull();

  fireEvent.keyDown(pdfWin(), { key: 'Escape' });
  await screen.findByRole('button', { name: /File it/ });
  await waitFor(() => expect(document.querySelector('.win')).toHaveFocus());
  await pause();
  expect(document.querySelector('.money')).toBeNull();
  expect(screen.queryByRole('dialog', { name: BUTTON })).toBeNull();
  expect(core.called('snap_start')).toEqual([]);
});
