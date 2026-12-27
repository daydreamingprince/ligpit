// Phone Snap and PDF pages together, with both switches on for this test only.
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { clearMocks } from '@tauri-apps/api/mocks';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';

vi.mock('./switch', () => ({ PHONE_SNAP: true }));
vi.mock('../pdftools/switch', () => ({ PDF_PAGES: true }));

import App from '../../App';
import { installFakeCore } from '../../dev/fakeCore';
import { fake } from '../../dev/papers';

const BUTTON = 'Snap with phone';

beforeEach(() => {
  vi.stubGlobal('IntersectionObserver', class { observe() {} disconnect() {} });
});

afterEach(() => {
  cleanup();
  clearMocks();
  vi.unstubAllGlobals();
});

async function openSnap() {
  const core = installFakeCore({ inbox: [fake(1, 'warranty')] });
  render(<App />);
  await screen.findByRole('button', { name: /File it/ });
  fireEvent.click(screen.getByRole('button', { name: BUTTON }));
  await screen.findByRole('dialog', { name: BUTTON });
  await waitFor(() => expect(core.called('snap_start')).toHaveLength(1));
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
