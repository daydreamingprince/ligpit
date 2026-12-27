// Leaving PDF pages from the app while a shared-font warning waits, with the switch on.
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { clearMocks } from '@tauri-apps/api/mocks';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';

vi.mock('./switch', () => ({ PDF_PAGES: true }));

import App from '../../App';
import { installFakeCore } from '../../dev/fakeCore';
import { fake } from '../../dev/papers';

beforeEach(() => {
  vi.stubGlobal('IntersectionObserver', class { observe() {} disconnect() {} });
});

afterEach(() => {
  cleanup();
  clearMocks();
  vi.unstubAllGlobals();
});

async function warningInApp() {
  const core = installFakeCore({ inbox: [fake(1, 'warranty')], pageCount: 2, pdfSaveWarning: true });
  render(<App />);
  await screen.findByRole('button', { name: /File it/ });
  fireEvent.click(screen.getByRole('button', { name: 'PDF pages' }));
  await screen.findByRole('button', { name: /Turn left/ });
  fireEvent.click(screen.getByRole('button', { name: 'Save as a new file' }));
  await screen.findByRole('heading', { name: 'Some letter shapes stay in the file.' });
  const jobId = String(core.called('save_pdfs')[0]!.jobId);
  return { core, jobId };
}

async function noMoreCalls() {
  await act(async () => { await new Promise((done) => setTimeout(done, 20)); });
}

test('Back to desk while a shared-font warning waits cancels that job once', async () => {
  const { core, jobId } = await warningInApp();
  fireEvent.click(screen.getByRole('button', { name: /Back to desk/ }));
  await screen.findByRole('button', { name: /File it/ });
  await waitFor(() => expect(core.called('cancel_pdf_job')).toEqual([{ jobId }]));
  await noMoreCalls();
  expect(core.called('cancel_pdf_job')).toEqual([{ jobId }]);
  expect(core.called('place_pdf_save')).toEqual([]);
  expect(screen.queryByRole('heading', { name: 'PDF pages' })).toBeNull();
});

test('the folder going missing while a shared-font warning waits leaves PDF pages and cancels once', async () => {
  const { core, jobId } = await warningInApp();
  core.setStatus({ state: 'missing', code: 'vaultMissing' });
  await act(async () => fireEvent.focus(window));
  await screen.findByRole('heading', { name: 'Ligpit can’t find your folder.' });
  await waitFor(() => expect(core.called('cancel_pdf_job')).toEqual([{ jobId }]));
  await noMoreCalls();
  expect(core.called('cancel_pdf_job')).toEqual([{ jobId }]);
  expect(core.called('place_pdf_save')).toEqual([]);
  expect(screen.queryByRole('heading', { name: 'PDF pages' })).toBeNull();
});
