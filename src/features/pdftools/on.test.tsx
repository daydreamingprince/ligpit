// PDF pages opened from the app, with the switch turned on for these tests only.
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { clearMocks } from '@tauri-apps/api/mocks';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';

vi.mock('./switch', () => ({ PDF_PAGES: true }));

import App from '../../App';
import { installFakeCore, type Scenario } from '../../dev/fakeCore';
import { fake } from '../../dev/papers';

beforeEach(() => {
  vi.stubGlobal('IntersectionObserver', class { observe() {} disconnect() {} });
});

afterEach(() => {
  cleanup();
  clearMocks();
  vi.unstubAllGlobals();
});

async function open(scenario: Scenario) {
  const core = installFakeCore(scenario);
  render(<App />);
  return core;
}

// A key pressed as soon as the DOM shows the screen, before React's passive effects get a turn.
const pressEscapeWhenShown = (shown: () => boolean) => new Promise<void>((resolve) => {
  const watcher = new MutationObserver(() => {
    if (!shown()) return;
    watcher.disconnect();
    fireEvent.keyDown(document.activeElement ?? window, { key: 'Escape' });
    resolve();
  });
  watcher.observe(document.body, { childList: true, subtree: true });
});

const pdfOnDesk = () => fake(1, 'warranty');

test('a PDF on the desk offers PDF pages beside File it, with the split hint', async () => {
  const core = await open({ inbox: [pdfOnDesk()] });
  await screen.findByRole('button', { name: /File it/ });
  const entry = screen.getByRole('button', { name: 'PDF pages' });
  expect(document.querySelector('.hint')).toHaveTextContent('Split it, join it, turn or remove pages.');

  fireEvent.click(entry);
  await screen.findByRole('button', { name: /Turn left/ });
  expect(screen.getByRole('heading', { name: 'PDF pages' })).toBeTruthy();
  expect(core.called('list_pdfs')).toHaveLength(1);
  expect(core.called('open_pdf')).toEqual([{ id: '1' }]);
  expect(screen.getByText('This PDF has one page. You can turn it and save a copy.')).toBeTruthy();
  expect(screen.getByRole('button', { name: 'Save as a new file' })).toBeTruthy();

  // The desk's keys stay out of the way while PDF pages has the screen.
  fireEvent.keyDown(document.activeElement ?? window, { key: 'k', metaKey: true });
  expect(screen.queryByRole('dialog', { name: 'Search' })).toBeNull();
});

test('a picture on the desk has no PDF pages entry and keeps its usual hint', async () => {
  await open({ inbox: [fake(1, 'receipt')] });
  await screen.findByRole('button', { name: /File it/ });
  expect(screen.queryByRole('button', { name: 'PDF pages' })).toBeNull();
  expect(document.querySelector('.hint')).toHaveTextContent('Underlined words can be changed.');
});

test('Back to desk closes the opened papers and puts the keyboard on the desk', async () => {
  const core = await open({ inbox: [pdfOnDesk()] });
  await screen.findByRole('button', { name: /File it/ });
  fireEvent.click(screen.getByRole('button', { name: 'PDF pages' }));
  await screen.findByRole('button', { name: /Turn left/ });

  fireEvent.click(screen.getByRole('button', { name: /Back to desk/ }));
  await screen.findByRole('button', { name: /File it/ });
  await waitFor(() => expect(core.called('close_pdfs')).toEqual([{ ids: ['1'] }]));
  await waitFor(() => expect(document.querySelector('.win')).toHaveFocus());
  expect(screen.queryByRole('heading', { name: 'PDF pages' })).toBeNull();
});

test('Escape goes from the laid-out pages to the choosing screen, and again to the desk', async () => {
  const core = await open({ inbox: [pdfOnDesk()] });
  await screen.findByRole('button', { name: /File it/ });
  fireEvent.click(screen.getByRole('button', { name: 'PDF pages' }));
  await screen.findByRole('button', { name: /Turn left/ });

  fireEvent.keyDown(document.activeElement ?? window, { key: 'Escape' });
  await screen.findByRole('heading', { name: 'Which papers?' });
  await waitFor(() => expect(core.called('close_pdfs')).toEqual([{ ids: ['1'] }]));

  fireEvent.keyDown(document.activeElement ?? window, { key: 'Escape' });
  await screen.findByRole('button', { name: /File it/ });
  await waitFor(() => expect(document.querySelector('.win')).toHaveFocus());
  expect(screen.queryByRole('heading', { name: 'Which papers?' })).toBeNull();
  expect(core.called('close_pdfs')).toHaveLength(1);
});

test('Escape works on the first frame the laid-out pages show', async () => {
  await open({ inbox: [pdfOnDesk()] });
  await screen.findByRole('button', { name: /File it/ });
  const laidOut = pressEscapeWhenShown(() => !!screen.queryByRole('button', { name: /Turn left/ }));
  fireEvent.click(screen.getByRole('button', { name: 'PDF pages' }));
  await laidOut;
  await screen.findByRole('heading', { name: 'Which papers?' });
});

test('a filed PDF preview offers PDF pages, and closing it forgets the paper', async () => {
  const core = await open({
    shelves: [[0, null], [1, '2026-11-02_Juniper-Home_kettle-warranty.pdf'], [0, null], [0, null], [0, null], [0, null]],
  });
  await screen.findByRole('heading', { name: 'Your desk is ready.' });
  fireEvent.click(screen.getByRole('button', { name: /^Open Warranties/ }));
  const look = await screen.findByRole('button', { name: /Look closer at/ });
  fireEvent.click(look);

  const dialog = await screen.findByRole('dialog');
  const entry = await within(dialog).findByRole('button', { name: 'PDF pages' });
  fireEvent.click(entry);
  await screen.findByRole('button', { name: /Turn left/ });
  expect(screen.queryByRole('dialog')).toBeNull();
  expect(core.called('open_pdf')).toEqual([{ id: '20000' }]);

  fireEvent.click(screen.getByRole('button', { name: /Back to desk/ }));
  await screen.findByRole('heading', { name: 'Your desk is ready.' });
  await waitFor(() => expect(core.called('close_pdfs')).toEqual([{ ids: ['20000'] }]));
  await waitFor(() => expect(document.querySelector('.win')).toHaveFocus());
});

test('a filed picture preview has no PDF pages entry', async () => {
  await open({
    shelves: [[1, '2026-12-18_groceries-receipt.jpg'], [0, null], [0, null], [0, null], [0, null], [0, null]],
  });
  await screen.findByRole('heading', { name: 'Your desk is ready.' });
  fireEvent.click(screen.getByRole('button', { name: /^Open Receipts/ }));
  fireEvent.click(await screen.findByRole('button', { name: /Look closer at/ }));
  const dialog = await screen.findByRole('dialog');
  await within(dialog).findByRole('button', { name: 'Show the text' });
  expect(within(dialog).queryByRole('button', { name: 'PDF pages' })).toBeNull();
});
