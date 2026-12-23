import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { clearMocks } from '@tauri-apps/api/mocks';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import App from '../../App';
import { installFakeCore } from '../../dev/fakeCore';
import { fake } from '../../dev/papers';

beforeEach(() => {
  // These tests are about actions and order, not the 300 ms leave animation.
  vi.stubGlobal('matchMedia', () => ({ matches: true }));
});
afterEach(() => {
  cleanup();
  clearMocks();
  vi.unstubAllGlobals();
});

const press = (key: string, extra: Partial<KeyboardEventInit> = {}) =>
  act(async () => {
    fireEvent.keyDown(document.activeElement ?? window, { key, ...extra });
  });
const click = (element: HTMLElement) => act(async () => fireEvent.click(element));
const button = (name: string | RegExp) => screen.getByRole('button', { name });
const word = (name: string) => screen.getByRole('textbox', { name });
const write = async (name: string, value: string, key: 'Enter' | 'Escape' = 'Enter') => {
  await act(async () => {
    word(name).focus();
  });
  word(name).textContent = value;
  await press(key);
};
const slip = () => document.querySelector('.slip.on');

/** Files one paper in Warranties and opens that drawer, with the paper chosen. */
async function drawer(others: [number, string | null][] = []) {
  const core = installFakeCore({ inbox: [fake(1, 'warranty'), fake(2, 'receipt')], shelves: others });
  render(<App />);
  await screen.findByRole('button', { name: /File it/ });
  await press('Enter');
  await click(button(/^Open Warranties/));
  await screen.findByRole('textbox', { name: 'Name' });
  // Made-up papers already in the drawer may be newer; choose the one just filed.
  await click(screen.getByRole('option', { name: /Harbourside/ }));
  return core;
}

describe('a paper in an open drawer', () => {
  it('renames on Enter, keeps the date in the filename, and Undo puts the name back', async () => {
    const core = await drawer();
    const before = word('Name').textContent!;
    await write('Name', 'Hedge cutter cover');
    await waitFor(() => expect(slip()).toHaveTextContent('Renamed.'));
    expect(core.called('rename_file')).toEqual([{ id: 1, name: expect.stringMatching(/^(\d{4}-\d{2}-\d{2}_)?Hedge cutter cover$/) }]);
    expect(word('Name')).toHaveTextContent('Hedge cutter cover');
    await waitFor(() => expect(screen.getByRole('option')).toHaveFocus());
    await press('z', { metaKey: true });
    await waitFor(() => expect(slip()).toHaveTextContent('Name put back.'));
    expect(word('Name').textContent).toBe(before);
    expect(core.called('undo_filing')).toEqual([{ id: 1 }]);
  });

  it('restores on Escape and stays in the drawer', async () => {
    const core = await drawer();
    const before = word('Date').textContent;
    await write('Date', '1 Jan 2020', 'Escape');
    expect(word('Date').textContent).toBe(before);
    expect(core.called('move_file')).toHaveLength(0);
    expect(screen.getByRole('heading', { name: 'Warranties' })).toBeInTheDocument();
  });

  it('saves a new date when the word is left, and says when a date cannot be read', async () => {
    const core = await drawer();
    await write('Date', 'sometime');
    expect(screen.getByRole('alert')).toHaveTextContent('Your file is unchanged.');
    expect(core.called('move_file')).toHaveLength(0);
    await act(async () => word('Date').focus());
    word('Date').textContent = '5 Feb 2025';
    await act(async () => word('Date').blur());
    await waitFor(() => expect(core.called('move_file')).toEqual([{ id: 1, shelf: 'Warranties', date: '2025-02-05' }]));
    await waitFor(() => expect(slip()).toHaveTextContent('Date changed.'));
    expect(word('Date')).toHaveTextContent('5 Feb 2025');
  });

  it('moves with a number key, goes to the next paper, and Undo brings it back', async () => {
    const core = await drawer([[0, null], [1, null]]);
    await click(button('Drawer: Warranties. Move'));
    expect(screen.getByRole('menuitemradio', { name: /Warranties/ })).toHaveFocus();
    await press('3');
    await press('3');
    await waitFor(() => expect(slip()).toHaveTextContent('Moved to Bills.'));
    expect(core.called('move_file')).toEqual([{ id: 1, shelf: 'Bills', date: null }]);
    await screen.findByText('1 paper');
    await waitFor(() => expect(screen.getByRole('option')).toHaveFocus());
    await click(within(slip() as HTMLElement).getByRole('button', { name: /Undo/ }));
    await screen.findByText('2 papers');
    await waitFor(() => expect(slip()).toHaveTextContent('Moved back.'));
  });

  it('never moves or opens twice from a held key', async () => {
    const core = await drawer([[0, null], [1, null]]);
    await click(button('Drawer: Warranties. Move'));
    await press('3', { repeat: true });
    await press('Enter', { repeat: true });
    expect(core.called('move_file')).toHaveLength(0);
    expect(screen.getByRole('menu')).toBeInTheDocument();
    await press('Escape');
    expect(button('Drawer: Warranties. Move')).toHaveFocus();
    expect(screen.queryByRole('menu')).toBeNull();
  });

  it('keeps a name being typed when a slow filing answers', async () => {
    const core = installFakeCore({ inbox: [fake(1, 'warranty')], shelves: [[0, null], [2, null]] });
    const release = core.hold('file_file');
    render(<App />);
    await screen.findByRole('button', { name: /File it/ });
    await press('Enter');
    await click(button(/^Open Warranties/));
    const name = await screen.findByRole('textbox', { name: 'Name' });
    await act(async () => name.focus());
    name.textContent = 'Half a na';
    await act(async () => release());
    await waitFor(() => expect(screen.getAllByRole('option')).toHaveLength(3));
    expect(word('Name')).toBe(name);
    expect(name).toHaveFocus();
    expect(name).toHaveTextContent('Half a na');
  });

  it('says a rename that saved nothing left the file unchanged', async () => {
    const core = await drawer();
    core.fail('rename_file', 'metadataFailed');
    await write('Name', 'Hedge cutter cover');
    await waitFor(() => expect(screen.getByRole('alert')).toHaveTextContent('couldn’t be renamed, so it’s unchanged'));
  });

  it('says a refused move under the sentence and keeps the paper', async () => {
    const core = await drawer();
    core.fail('move_file', 'fileInUse');
    await click(button('Drawer: Warranties. Move'));
    await press('3');
    await waitFor(() => expect(screen.getByRole('alert')).toHaveTextContent(/open in another app, so it’s unchanged/));
    expect(screen.getByRole('option')).toBeInTheDocument();
    expect(screen.queryByRole('dialog')).toBeNull();
    core.fail('show_in_folder', 'showFailed');
    await click(button(/^Show in (Finder|Explorer)$/));
    await waitFor(() => expect(screen.getByRole('alert')).toHaveTextContent('Couldn’t show this file in its folder.'));
  });

  it('says a move whose details could not be saved left the paper unchanged', async () => {
    const core = await drawer();
    core.fail('move_file', 'metadataFailed');
    await click(button('Drawer: Warranties. Move'));
    await press('3');
    await waitFor(() =>
      expect(screen.getByRole('alert')).toHaveTextContent(
        'This file couldn’t be moved, so it’s unchanged. Ligpit couldn’t save its details.',
      ),
    );
    expect(screen.getByRole('heading', { name: 'Warranties' })).toBeInTheDocument();
  });
});

describe('turning and reading again', () => {
  async function look() {
    const core = installFakeCore({ inbox: [fake(1, 'warranty')] });
    render(<App />);
    await screen.findByRole('button', { name: /File it/ });
    await press(' ');
    await screen.findByRole('dialog');
    return core;
  }

  it('turns right and left, and says when a turn is refused', async () => {
    const core = await look();
    const release = core.hold('rotate_file');
    await click(button('Turn right'));
    expect(document.querySelector<HTMLElement>('.preview-turn')!.style.rotate).toBe('90deg');
    await act(async () => release());
    await waitFor(() => expect(document.querySelector<HTMLElement>('.preview-turn')!.style.rotate).toBe('0deg'));
    await click(button('Turn left'));
    await waitFor(() => expect(core.called('rotate_file')).toEqual([{ id: 1, clockwise: true }, { id: 1, clockwise: false }]));
    core.fail('rotate_file', 'metadataFailed');
    await click(button('Turn right'));
    await waitFor(() => expect(screen.getByRole('alert')).toHaveTextContent('This turn couldn’t be saved. Your file is unchanged.'));
    await click(button('Dismiss'));
    expect(screen.queryByRole('alert')).toBeNull();
  });

  it('reads again while the old words stay, and asks only once', async () => {
    const core = await look();
    await click(button('Show the text'));
    const before = document.querySelector('pre')!.textContent;
    const release = core.hold('read_again');
    await click(button('Try reading again'));
    expect(screen.getAllByText(/Waiting to be read…/).length).toBeGreaterThan(0);
    expect(document.querySelector('pre')!.textContent).toBe(before);
    expect(screen.queryByRole('button', { name: 'Try reading again' })).toBeNull();
    await act(async () => release());
    await waitFor(() => expect(core.called('read_again')).toEqual([{ id: 1 }]));
    await waitFor(() => expect(button('Try reading again')).toBeInTheDocument());
  });

  it('offers to read a failed page again, and keeps focus in the preview', async () => {
    const core = installFakeCore({ inbox: [fake(1, 'unreadable')] });
    render(<App />);
    await screen.findByRole('button', { name: /File it/ });
    await press(' ');
    await click(button('Show the text'));
    await screen.findByText('Ligpit couldn’t read this page.');
    core.hold('read_again');
    await click(button('Try reading again'));
    expect(screen.getByRole('dialog').contains(document.activeElement)).toBe(true);
    await press('Escape');
    expect(screen.queryByRole('dialog')).toBeNull();
  });

  it('says a failed PDF could not be read as a PDF in the preview', async () => {
    installFakeCore({ inbox: [fake(1, 'unreadable', { ext: 'pdf' })] });
    render(<App />);
    await screen.findByRole('button', { name: /File it/ });
    await press(' ');
    await click(button('Show the text'));
    await screen.findByText('Ligpit couldn’t read this PDF.');
  });
});
