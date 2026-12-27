import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { clearMocks } from '@tauri-apps/api/mocks';
import { afterEach, expect, it, vi } from 'vitest';
import App from '../../App';
import { installFakeCore } from '../../dev/fakeCore';

// The app as it will be once 0.4 turns the one switch on. App.test.tsx holds it off.
vi.mock('./on', () => ({ MONEY_PAGE: true }));

afterEach(() => {
  cleanup();
  clearMocks();
});

it('with the switch on, has Money in the header and opens the new page with R and by the button', async () => {
  const core = installFakeCore({ inbox: [] });
  render(<App />);
  await screen.findByText('Your desk is ready.');
  const entry = screen.getByRole('button', { name: 'Money' });
  expect(entry).toHaveAttribute('aria-keyshortcuts', 'R');
  await act(async () => void fireEvent.keyDown(document.body, { key: 'r' }));
  await waitFor(() => expect(document.querySelector('.money.mp')).not.toBeNull());
  expect(core.called('money_book')).toHaveLength(1);
  await act(async () => void fireEvent.keyDown(document.body, { key: 'Escape' }));
  await waitFor(() => expect(document.querySelector('.money')).toBeNull());
  await act(async () => void fireEvent.click(entry));
  expect(document.querySelector('.money.mp')).not.toBeNull();
});

it('takes Cmd or Ctrl and P only while Money is open', async () => {
  const core = installFakeCore({ inbox: [] });
  render(<App />);
  await screen.findByText('Your desk is ready.');
  expect(fireEvent.keyDown(document.body, { key: 'p', metaKey: true })).toBe(true);
  expect(core.called('money_print')).toHaveLength(0);
  await act(async () => void fireEvent.keyDown(document.body, { key: 'r' }));
  await waitFor(() => expect(document.querySelector('.money.mp')).not.toBeNull());
  expect(fireEvent.keyDown(document.body, { key: 'p', metaKey: true })).toBe(false);
  expect(fireEvent.keyDown(document.body, { key: 'p', ctrlKey: true })).toBe(false);
  await waitFor(() => expect(core.called('money_print')).toHaveLength(2));
  await act(async () => void fireEvent.keyDown(document.body, { key: 'Escape' }));
  await waitFor(() => expect(document.querySelector('.money')).toBeNull());
  expect(fireEvent.keyDown(document.body, { key: 'p', metaKey: true })).toBe(true);
  expect(core.called('money_print')).toHaveLength(2);
});
