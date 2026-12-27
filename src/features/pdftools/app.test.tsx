// The switch for PDF pages, in the app itself.
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { clearMocks } from '@tauri-apps/api/mocks';
import { afterEach, expect, test } from 'vitest';
import App from '../../App';
import { installFakeCore } from '../../dev/fakeCore';
import { fake } from '../../dev/papers';
import { PDF_PAGES } from './switch';

afterEach(() => {
  cleanup();
  clearMocks();
});

test('the switch is off, and the app shows no way into PDF pages', async () => {
  expect(PDF_PAGES).toBe(false);
  const core = installFakeCore({ inbox: [fake(1, 'warranty')] });
  render(<App />);
  await screen.findByRole('button', { name: /File it/ });
  expect(screen.queryByRole('button', { name: /PDF pages/i })).toBeNull();
  fireEvent.keyDown(document.activeElement ?? window, { key: ' ' });
  await screen.findByRole('dialog');
  expect(screen.queryByRole('button', { name: /PDF pages/i })).toBeNull();
  expect(screen.queryByRole('dialog', { name: 'PDF pages' })).toBeNull();
  expect(core.called('list_pdfs')).toHaveLength(0);
});
