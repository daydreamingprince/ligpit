import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { clearMocks } from '@tauri-apps/api/mocks';
import App from '../../App';
import { installFakeCore } from '../../dev/fakeCore';

afterEach(() => {
  cleanup();
  clearMocks();
});

it('sets a reminder on a filed paper, says its date once, and Cmd+Z takes it back', async () => {
  const core = installFakeCore({ shelves: [[2, '2026-11-28_Northlight_receipt.jpg']] });
  render(<App />);
  fireEvent.click(await screen.findByRole('button', { name: /Open Receipts/ }));
  fireEvent.click(await screen.findByRole('button', { name: 'Add a reminder' }));
  const date = screen.getByRole('textbox', { name: /^Date to remember/ });
  date.textContent = '4 Mar 2027';
  fireEvent.input(date);
  fireEvent.blur(date);
  await screen.findByText(/Reminder set for 4 Mar 2027/);
  expect(document.querySelectorAll('.filed [role="textbox"][aria-label="Date to remember"]')).toHaveLength(1);
  expect(document.querySelector('.filed .sentence')!.textContent).not.toContain('4 Mar 2027');
  fireEvent.keyDown(window, { key: 'z', metaKey: true });
  await screen.findByText('Put back.');
  expect(core.called('remove_reminder')).toHaveLength(1);
  expect(core.called('undo_filing')).toEqual([]);
});
