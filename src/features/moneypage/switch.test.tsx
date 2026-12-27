import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { clearMocks } from '@tauri-apps/api/mocks';
import { afterEach, expect, it, vi } from 'vitest';
import App from '../../App';
import { installFakeCore } from '../../dev/fakeCore';
import { fake } from '../../dev/papers';

// The app as it will be once 0.4 turns the one switch on. App.test.tsx holds it off.
vi.mock('./on', () => ({ MONEY_PAGE: true }));
vi.mock('../remove/ready', () => ({ canRemove: () => true }));

afterEach(() => {
  cleanup();
  clearMocks();
});

it('with the switch on, has Money in the header and opens the new page with T and by the button', async () => {
  const core = installFakeCore({ inbox: [] });
  render(<App />);
  await screen.findByText('Your desk is ready.');
  const entry = screen.getByRole('button', { name: 'Money' });
  expect(entry).toHaveAttribute('aria-keyshortcuts', 'T');
  await act(async () => void fireEvent.keyDown(document.body, { key: 't' }));
  await waitFor(() => expect(document.querySelector('.money.mp')).not.toBeNull());
  expect(core.called('money_book')).toHaveLength(1);
  await act(async () => void fireEvent.keyDown(document.body, { key: 'Escape' }));
  await waitFor(() => expect(document.querySelector('.money')).toBeNull());
  await act(async () => void fireEvent.click(entry));
  expect(document.querySelector('.money.mp')).not.toBeNull();
});

it('with the switch on, lists Money as T on the keys card', async () => {
  installFakeCore({ inbox: [] });
  render(<App />);
  await screen.findByText('Your desk is ready.');
  await act(async () => void fireEvent.keyDown(document.body, { key: '?' }));
  const keys = await screen.findByRole('dialog', { name: 'Keys on the desk' });
  const money = [...keys.querySelectorAll('dt')].find((dt) => dt.textContent === 'Money');
  expect(money?.nextElementSibling?.textContent).toMatch(/^T/);
  expect(money?.nextElementSibling?.textContent).not.toContain('R');
});

it('opens Money with T from the desk with a paper in front, but not from a text field being typed in', async () => {
  const core = installFakeCore({ inbox: [fake(1, 'receipt')] });
  render(<App />);
  await screen.findByRole('button', { name: /File it/ });
  const item = screen.getByRole('textbox', { name: 'Item' });
  act(() => item.focus());
  await act(async () => void fireEvent.keyDown(item, { key: 't' }));
  expect(document.querySelector('.money')).toBeNull();
  expect(core.called('money_book')).toHaveLength(0);
  const win = document.querySelector<HTMLElement>('.win')!;
  act(() => win.focus());
  await act(async () => void fireEvent.keyDown(win, { key: 't' }));
  await waitFor(() => expect(document.querySelector('.money.mp')).not.toBeNull());
  expect(core.called('money_book')).toHaveLength(1);
});

it('with the switch on, leaves R on the desk to removing the paper in front', async () => {
  const core = installFakeCore({ inbox: [fake(1, 'receipt')] });
  render(<App />);
  await screen.findByRole('button', { name: /File it/ });
  const win = document.querySelector<HTMLElement>('.win')!;
  act(() => win.focus());
  await act(async () => void fireEvent.keyDown(win, { key: 'r' }));
  await screen.findByRole('alertdialog');
  expect(document.querySelector('.money')).toBeNull();
  expect(core.called('money_book')).toHaveLength(0);
  await act(async () => void fireEvent.click(screen.getByRole('button', { name: 'Keep it' })));
  expect(screen.queryByRole('alertdialog')).toBeNull();
});

it('takes Cmd or Ctrl and P only while Money is open', async () => {
  const core = installFakeCore({ inbox: [] });
  render(<App />);
  await screen.findByText('Your desk is ready.');
  expect(fireEvent.keyDown(document.body, { key: 'p', metaKey: true })).toBe(true);
  expect(core.called('money_print')).toHaveLength(0);
  await act(async () => void fireEvent.keyDown(document.body, { key: 't' }));
  await waitFor(() => expect(document.querySelector('.money.mp')).not.toBeNull());
  expect(fireEvent.keyDown(document.body, { key: 'p', metaKey: true })).toBe(false);
  expect(fireEvent.keyDown(document.body, { key: 'p', ctrlKey: true })).toBe(false);
  await waitFor(() => expect(core.called('money_print')).toHaveLength(2));
  await act(async () => void fireEvent.keyDown(document.body, { key: 'Escape' }));
  await waitFor(() => expect(document.querySelector('.money')).toBeNull());
  expect(fireEvent.keyDown(document.body, { key: 'p', metaKey: true })).toBe(true);
  expect(core.called('money_print')).toHaveLength(2);
});
