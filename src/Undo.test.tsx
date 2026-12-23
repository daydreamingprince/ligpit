import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { clearMocks } from '@tauri-apps/api/mocks';
import { afterEach, describe, expect, it, vi } from 'vitest';
import App from './App';
import { installFakeCore, type Scenario } from './dev/fakeCore';
import { fake } from './dev/papers';
import { createDeskStore } from './features/desk/deskStore';

afterEach(() => {
  cleanup();
  clearMocks();
});

const three = () => [fake(1, 'warranty'), fake(2, 'receipt'), fake(3, 'bill')];

async function open(scenario: Scenario = { inbox: three() }) {
  const core = installFakeCore(scenario);
  render(<App />);
  await screen.findByRole('button', { name: /File it/ });
  return core;
}

const press = (key: string, extra: Partial<KeyboardEventInit> = {}) =>
  act(async () => {
    fireEvent.keyDown(document.activeElement ?? window, { key, ...extra });
  });
const undo = () => press('z', { metaKey: true });
const slip = () => document.querySelector('.slip.on');
// The paper on the desk. With only one waiting there is no pile to look in.
const onDesk = () => document.querySelector('.stage .sheet')!.getAttribute('aria-label');
const pile = () => screen.queryAllByRole('option').map((o) => o.getAttribute('title') ?? o.textContent);
const count = (shelf: string) => document.querySelector(`[data-shelf="${shelf}"] em`)!.textContent;

describe('undo', () => {
  it('takes back three filings in a row, newest first, into their old places', async () => {
    const core = await open();
    const before = pile();
    await press('Enter');
    await press('Enter');
    await press('Enter');
    await screen.findByText('Your desk is clear.');
    await undo();
    await waitFor(() => expect(onDesk()).toMatch(/Water bill/));
    await undo();
    await undo();
    await waitFor(() => expect(core.called('undo_filing')).toEqual([{ id: 3 }, { id: 2 }, { id: 1 }]));
    await waitFor(() => expect(pile()).toEqual(before));
    expect(onDesk()).toMatch(/warranty/);
    await waitFor(() => expect([count('Warranties'), count('Receipts'), count('Bills')]).toEqual(['0', '0', '0']));
    await waitFor(() => expect(slip()).toHaveTextContent('Put back on your desk.'));
    await undo();
    expect(core.called('undo_filing')).toHaveLength(3);
  });

  it('keeps the words the person changed', async () => {
    const core = await open();
    const box = screen.getByRole('textbox', { name: 'Store or issuer' });
    act(() => box.focus());
    box.textContent = 'Harbour Tools';
    fireEvent.input(box);
    await press('Enter');
    await press('5');
    await press('Enter');
    await undo();
    expect(screen.getByRole('textbox', { name: 'Store or issuer' })).toHaveTextContent('Harbour Tools');
    expect(screen.getByRole('button', { name: 'Drawer: Medical. Change' })).toBeInTheDocument();
    await press('Enter');
    await waitFor(() => expect(core.filed.at(-1)!.edits).toEqual({ shelf: 'Medical', store: 'Harbour Tools' }));
  });

  it('waits for a filing that has not finished, and returns the paper at once', async () => {
    const core = await open();
    const release = core.hold('file_file');
    await press('Enter');
    await undo();
    expect(onDesk()).toMatch(/warranty/);
    expect(count('Warranties')).toBe('0');
    expect(core.called('undo_filing')).toEqual([]);
    await act(async () => release());
    await waitFor(() => expect(slip()).toHaveTextContent('Put back on your desk.'));
    expect(core.inbox()).toEqual([1, 2, 3]);
    expect(count('Warranties')).toBe('0');
  });

  it('files, undoes and files the same paper again, however fast', async () => {
    const core = await open();
    const release = core.hold('file_file');
    await press('Enter');
    await undo();
    await press('Enter');
    await act(async () => release());
    await waitFor(() => expect(core.filed).toHaveLength(2));
    const calls = core.calls.map((c) => c.cmd).filter((c) => c === 'file_file' || c === 'undo_filing');
    expect(calls).toEqual(['file_file', 'undo_filing', 'file_file']);
    expect(core.inbox()).toEqual([2, 3]);
    await waitFor(() => expect(count('Warranties')).toBe('1'));
    expect(pile()).toHaveLength(2);
    await waitFor(() => expect(slip()).toHaveTextContent('Filed in Warranties.'));
  });

  it('says so when it cannot, leaves the file where it is, and does not reach for the one before', async () => {
    const core = await open();
    await press('Enter');
    await press('Enter');
    core.fail('undo_filing', 'undoUnavailable');
    await undo();
    await waitFor(() =>
      expect(slip()).toHaveTextContent('Couldn’t undo. The file has since moved or changed, so it stays where it is.'),
    );
    expect(onDesk()).toMatch(/Water bill/);
    expect(screen.queryAllByRole('option')).toHaveLength(0);
    expect(count('Receipts')).toBe('1');
    core.fail('undo_filing', null);
    await undo();
    expect(core.called('undo_filing')).toEqual([{ id: 2 }]);
    expect(onDesk()).toMatch(/Water bill/);
    expect(count('Receipts')).toBe('1');
  });

  it('leaves Cmd and Ctrl+Z to the word being typed', async () => {
    const core = await open();
    await press('Enter');
    const box = screen.getByRole('textbox', { name: 'Item' });
    act(() => box.focus());
    expect(fireEvent.keyDown(box, { key: 'z', metaKey: true })).toBe(true);
    expect(fireEvent.keyDown(box, { key: 'z', ctrlKey: true })).toBe(true);
    expect(core.called('undo_filing')).toEqual([]);
  });

  it('ignores a held key, and Redo', async () => {
    const core = await open();
    await press('Enter');
    await press('z', { ctrlKey: true, repeat: true });
    await press('z', { metaKey: true, shiftKey: true });
    expect(core.called('undo_filing')).toEqual([]);
  });

  it('has a button in the slip that takes no focus', async () => {
    await open();
    await press('Enter');
    await waitFor(() => expect(slip()).toHaveTextContent('Filed in Warranties.'));
    const button = screen.getByRole('button', { name: /^Undo/ });
    expect(button).toHaveTextContent(/⌘Z|Ctrl Z/);
    expect(document.activeElement).not.toBe(button);
    expect(fireEvent.mouseDown(button)).toBe(false);
    await act(async () => fireEvent.click(button));
    await waitFor(() => expect(pile()).toHaveLength(3));
    expect(document.querySelector('.slip button')).toBeNull();
  });

  it('gives the new name when the old one was taken', async () => {
    await open({ inbox: three(), nameTaken: true });
    await press('Enter');
    await undo();
    await waitFor(() => expect(slip()?.textContent).toMatch(/^Put back as .+ \(2\)\.\w+, because the old name was taken\.$/));
    expect(document.querySelector('[aria-live]')).toHaveTextContent('because the old name was taken');
  });

  it('does not ask to undo a move that never happened', async () => {
    const core = await open();
    core.fail('file_file', 'moveFailed');
    const release = core.hold('file_file');
    await press('Enter');
    await undo();
    await act(async () => release());
    await waitFor(() => expect(slip()).toHaveTextContent('Put back on your desk.'));
    expect(core.called('undo_filing')).toEqual([]);
    expect(pile()).toHaveLength(3);
  });

  it('removes the copy in flight at once, and keeps a refusal up for 20 s', async () => {
    const core = installFakeCore({ inbox: three() });
    const store = createDeskStore();
    await store.start();
    await vi.waitFor(() => expect(store.current()?.ready).toBe(true));
    const cancel = vi.fn();
    store.file(() => ({ cancel }));
    core.fail('undo_filing', 'undoUnavailable');
    store.undo();
    expect(cancel).toHaveBeenCalledOnce();
    await vi.waitFor(() => expect(store.getState().slip?.message).toMatch(/Couldn’t undo/));
    expect(store.getState().slip?.ms).toBe(20_000);
  });
});

describe('an open drawer', () => {
  it('drops a paper once Undo has put it back on the desk', async () => {
    const core = await open();
    await press('Enter');
    await screen.findByText(/Filed in/);
    const shelf = core.filed[0]!.edits.shelf!;
    await act(async () => {
      fireEvent.click(document.querySelector(`.cabinet [data-shelf="${shelf}"]`)!);
    });
    await waitFor(() => expect(document.querySelectorAll('.shelf-row')).toHaveLength(1));
    const release = core.hold('undo_filing');
    await undo();
    await act(async () => release());
    await waitFor(() => expect(document.querySelectorAll('.shelf-row')).toHaveLength(0));
  });
});
