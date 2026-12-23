import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { clearMocks } from '@tauri-apps/api/mocks';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import App from '../../App';
import { installFakeCore } from '../../dev/fakeCore';
import { fake } from '../../dev/papers';
import type { FileView } from '../../lib/ipc';
import { createDeskStore } from '../desk/deskStore';
import { FiledSentence } from './FiledSentence';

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

describe('a second change typed before the first is saved', () => {
  const dated = () => word('Date').textContent;

  it('a rename typed while a date is saving keeps the new date', async () => {
    const core = await drawer();
    const release = core.hold('move_file');
    await write('Date', '5 Feb 2025');
    await write('Name', 'Hedge cutter cover');
    await act(async () => release());
    await waitFor(() => expect(core.called('rename_file')).toHaveLength(1));
    expect(core.called('rename_file')).toEqual([{ id: 1, name: '2025-02-05_Hedge cutter cover' }]);
  });

  it('a date changed right after a move keeps the new drawer', async () => {
    const core = await drawer([[0, null], [1, null]]);
    const release = core.hold('move_file');
    await click(button('Drawer: Warranties. Move'));
    await press('3');
    await write('Date', '5 Feb 2025');
    await act(async () => release());
    await waitFor(() => expect(core.called('move_file')).toHaveLength(2));
    expect(core.called('move_file')[1]).toEqual({ id: 1, shelf: 'Bills', date: '2025-02-05' });
  });

  it('drops a date typed behind a move that failed after moving, so the paper is not carried back', async () => {
    const core = await drawer([[0, null], [1, null]]);
    const release = core.hold('move_file');
    core.fail('move_file', 'indexFailed');
    await click(button('Drawer: Warranties. Move'));
    await press('3');
    await write('Date', '5 Feb 2025');
    await act(async () => release());
    await act(async () => new Promise((done) => setTimeout(done, 50)));
    expect(core.called('move_file')).toHaveLength(1);
  });

  it('saves the old date typed back while the new one is saving', async () => {
    const core = await drawer();
    const before = dated()!;
    const release = core.hold('move_file');
    await write('Date', '5 Feb 2025');
    await write('Date', before);
    await act(async () => release());
    await waitFor(() => expect(core.called('move_file')).toHaveLength(2));
  });
});

describe('a drawer with the drive gone', () => {
  const gone = async (cmd: string) => {
    const core = await drawer();
    core.fail(cmd, 'vaultMissing');
    core.setStatus({ state: 'missing' });
    return core;
  };
  const missing = () => screen.findByRole('heading', { name: /can.t find/i });

  it('a drawer command on a missing drive shows the missing-folder screen', async () => {
    await gone('move_file');
    await write('Date', '5 Feb 2025');
    await missing();
  });

  it('shows it for Show in Finder', async () => {
    await gone('show_in_folder');
    await click(button(/^Show in/));
    await missing();
  });

  it('shows it, not a lost file, from Look closer', async () => {
    await gone('get_file');
    await click(button('Look closer'));
    await missing();
  });

  it('shows it when a turn is refused', async () => {
    const core = await drawer();
    await click(button('Look closer'));
    core.fail('rotate_file', 'vaultMissing');
    core.setStatus({ state: 'missing' });
    await click(await screen.findByRole('button', { name: 'Turn right' }));
    await missing();
  });

  it('shows it when the drawer list cannot be read', async () => {
    const core = installFakeCore({ inbox: [fake(1, 'warranty')] });
    render(<App />);
    await screen.findByRole('button', { name: /File it/ });
    core.fail('list_shelf', 'vaultMissing');
    core.setStatus({ state: 'missing' });
    await click(button(/^Open Warranties/));
    await missing();
  });

  it('does not call a file lost when it could not be asked about', async () => {
    const core = await drawer();
    core.fail('get_file', 'internal');
    await click(button('Look closer'));
    await act(async () => new Promise((done) => setTimeout(done, 20)));
    expect(screen.queryByText(/isn.t here any more/)).toBeNull();
  });
});

describe('Look closer on a paper that cannot be read from the list of papers', () => {
  it('says so in words', async () => {
    const core = await drawer();
    core.fail('get_file', 'indexFailed');
    await click(button('Look closer'));
    const dialog = await screen.findByRole('dialog');
    await waitFor(() => expect(dialog).toHaveTextContent('Ligpit couldn’t finish that. Try again, or close Ligpit and open it again.'));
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
    await waitFor(() => expect(screen.getByRole('alert')).toHaveTextContent('This turn couldn’t be saved. Your file is unchanged. Try again.'));
    await click(button('Dismiss'));
    expect(screen.queryByRole('alert')).toBeNull();
  });

  it('reads again while the old words stay, and asks only once', async () => {
    const core = await look();
    await click(button('Show the text'));
    const before = document.querySelector('pre')!.textContent;
    const release = core.hold('read_again');
    await click(button('Read it again'));
    expect(screen.getAllByText(/Waiting to be read…/).length).toBeGreaterThan(0);
    expect(document.querySelector('pre')!.textContent).toBe(before);
    expect(screen.queryByRole('button', { name: 'Read it again' })).toBeNull();
    await act(async () => release());
    await waitFor(() => expect(core.called('read_again')).toEqual([{ id: 1 }]));
    await waitFor(() => expect(button('Read it again')).toBeInTheDocument());
  });

  it('offers to read a failed page again, and keeps focus in the preview', async () => {
    const core = installFakeCore({ inbox: [fake(1, 'unreadable')] });
    render(<App />);
    await screen.findByRole('button', { name: /File it/ });
    await press(' ');
    await click(button('Show the text'));
    await screen.findByText('Ligpit couldn’t read this page.');
    core.hold('read_again');
    // The paper on the desk behind offers the same words.
    await click(within(screen.getByRole('dialog')).getByRole('button', { name: 'Read it again' }));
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

describe('choosing another folder', () => {
  it('closes the preview and drawer of the folder before it', async () => {
    const core = await drawer();
    await click(button('Look closer'));
    expect(screen.getByRole('dialog')).toBeInTheDocument();
    core.setStatus({ state: 'missing' });
    await act(async () => fireEvent.focus(window));
    await screen.findByRole('heading', { name: /can.t find/i });
    core.setStatus({ state: 'ready', vault: '/Example/Other folder' });
    await act(async () => fireEvent.focus(window));
    await screen.findByRole('button', { name: /^Open Warranties/ });
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(screen.queryByRole('textbox', { name: 'Name' })).toBeNull();
  });
});

describe('a sentence opened on a list that has not caught up', () => {
  it('keeps the newer answer until the list shows it', async () => {
    installFakeCore({ inbox: [] });
    const store = createDeskStore();
    const row: FileView = { ...fake(1, 'warranty').view, shelf: 'Warranties', date: '2025-01-01' };
    const answer: FileView = { ...row, date: '2025-02-05', path: 'Warranties/2025/2025-02-05_Paper.jpg' };
    await act(async () => store.moved(answer));
    const view = (file: FileView) => (
      <FiledSentence file={file} store={store} onLook={() => {}} onLeave={async () => {}} onDone={() => {}} />
    );
    const shown = render(view(row));
    expect(store.latest(row)).toBe(answer);
    shown.rerender(view(answer));
    expect(store.latest(row)).toBe(row);
  });
});
