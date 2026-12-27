import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { clearMocks } from '@tauri-apps/api/mocks';
import { afterEach, describe, expect, it, vi } from 'vitest';
import App from './App';
import { installFakeCore, type Scenario } from './dev/fakeCore';
import { fake } from './dev/papers';
import { sampleCodes } from './dev/fakeQr';

afterEach(() => {
  cleanup();
  clearMocks();
});

async function open(scenario: Scenario) {
  const core = installFakeCore(scenario);
  render(<App />);
  if (scenario.inbox?.length) await screen.findByRole('button', { name: /File it|Fill it in/ });
  return core;
}

const press = (key: string, extra: Partial<KeyboardEventInit> = {}) =>
  act(async () => {
    fireEvent.keyDown(document.activeElement ?? window, { key, ...extra });
  });

const two = () => [fake(1, 'warranty'), fake(2, 'receipt')];

describe('the desk', () => {
  it('goes from a drop to a filed paper with the keyboard only', async () => {
    const core = installFakeCore({});
    render(<App />);
    await screen.findByText('Your desk is ready.');
    await act(() => core.drag('enter', ['/tmp/a.jpg']));
    expect(screen.getByText('Drop to add to your desk')).toBeInTheDocument();
    await act(() => core.drag('drop', ['/tmp/a.jpg']));
    await screen.findByRole('button', { name: /File it/ });
    expect(core.called('import_paths')).toEqual([{ paths: ['/tmp/a.jpg'] }]);
    await press('Enter');
    await screen.findByText('Your desk is clear.');
    await waitFor(() => expect(core.filed).toHaveLength(1));
    expect(core.filed[0]!.edits).toEqual({ shelf: 'Receipts' });
  });

  it('files the next paper on the next press and announces it', async () => {
    const core = await open({ inbox: two() });
    await press('Enter');
    await press('Enter');
    await screen.findByText('Your desk is clear.');
    await waitFor(() => expect(core.filed.map((f) => f.id)).toEqual([1, 2]));
    expect(document.querySelector('[aria-live]')).toHaveTextContent('Your desk is clear.');
  });

  it('ignores a held Enter', async () => {
    const core = await open({ inbox: two() });
    await press('Enter');
    await press('Enter', { repeat: true });
    expect(core.filed).toHaveLength(1);
  });

  it('will not file without a drawer, and a second Enter picks nothing', async () => {
    const core = await open({ inbox: [fake(1, 'unknown')] });
    await press('Enter');
    const menu = screen.getByRole('menu', { name: 'Choose a drawer' });
    expect(menu).toHaveFocus();
    await press('Enter');
    expect(core.filed).toHaveLength(0);
    expect(document.querySelector('.hint')).toHaveTextContent('Choose a drawer first: press 1 to 6.');
    await press('3');
    expect(screen.queryByRole('menu')).toBeNull();
    await press('Enter');
    expect(core.filed[0]!.edits).toEqual({ shelf: 'Bills' });
  });

  it('puts the paper back and says so when the move fails', async () => {
    await open({ inbox: two(), failures: { file_file: 'moveFailed' }, shelves: [[3, null], [8, null]] });
    await press('Enter');
    await waitFor(() => expect(document.querySelector('.slip')).toHaveTextContent('This file couldn’t be moved.'));
    expect(screen.getByRole('group', { name: 'Drawers' }).querySelector('[data-shelf="Warranties"]')).toHaveAccessibleName(
      'Open Warranties, 8 papers. This paper goes here',
    );
  });

  it('reloads without a fuss when the Vault changed', async () => {
    const core = await open({ inbox: two(), failures: { file_file: 'vaultChanged' } });
    const before = core.called('list_inbox').length;
    await press('Enter');
    await waitFor(() => expect(core.called('list_inbox').length).toBeGreaterThan(before));
    expect(document.querySelector('.slip')).not.toHaveTextContent(/couldn’t|went wrong/);
  });

  it('never files under the old date after an unreadable one, however often Enter is pressed', async () => {
    const core = await open({ inbox: two() });
    const box = screen.getByRole('textbox', { name: 'Date' });
    act(() => box.focus());
    box.textContent = '31 Feb 2026';
    fireEvent.input(box);
    await press('Enter');
    await press('Enter');
    await press('Enter');
    await act(async () => fireEvent.click(screen.getByRole('button', { name: /File it/ })));
    expect(core.filed).toHaveLength(0);
    expect(screen.getByRole('textbox', { name: 'Date, please check' })).toHaveTextContent('31 Feb 2026');
    await press('Escape');
    expect(screen.getByRole('textbox', { name: 'Date' })).toHaveTextContent('4 Mar 2026');
    await press('Enter');
    expect(core.filed).toHaveLength(1);
  });

  it('moves between papers with J and K but never while typing', async () => {
    await open({ inbox: two() });
    await press('j');
    expect(screen.getByRole('option', { selected: true })).toHaveAccessibleName(/Groceries receipt/);
    const item = screen.getByRole('textbox', { name: 'Item' });
    act(() => item.focus());
    await press('k');
    await press('m');
    expect(screen.getByRole('option', { selected: true })).toHaveAccessibleName(/Groceries receipt/);
    expect(screen.getByRole('button', { name: 'Sound on' })).toBeInTheDocument();
  });

  it('remembers Mute through the engine', async () => {
    const core = await open({ inbox: two() });
    await press('m');
    expect(screen.getByRole('button', { name: 'Sound off' })).not.toHaveAttribute('aria-pressed');
    expect(core.called('set_mute')).toEqual([{ mute: true }]);
  });

  it('lets a paper still being read be filled in by hand', async () => {
    const core = await open({ inbox: [fake(1, 'reading')] });
    await press('Enter');
    expect(core.filed).toHaveLength(0);
    await press('1');
    await screen.findByRole('button', { name: /File it/ });
    await press('Enter');
    expect(core.filed[0]!.edits).toEqual({ shelf: 'Receipts' });
  });

  it('takes on the reading when it arrives', async () => {
    const core = await open({ inbox: [fake(1, 'reading')] });
    expect(screen.getByText(/Still reading this one/)).toBeInTheDocument();
    await act(() => core.finishReading(1));
    expect(await screen.findByRole('textbox', { name: 'Store or issuer' })).toHaveTextContent('Northlight');
  });

  it('adds files chosen in the picker', async () => {
    const core = await open({ picked: ['/tmp/b.pdf'] });
    await screen.findByText('Your desk is ready.');
    await press('o', { metaKey: true });
    await waitFor(() => expect(core.called('import_paths')).toEqual([{ paths: ['/tmp/b.pdf'] }]));
  });

  it('says what was not added, once per drop', async () => {
    const refused = (name: string) => ({
      sourceName: name, status: 'notAdded' as const, path: null, duplicateOf: null, id: null, code: 'unsupportedType', message: null,
    });
    const core = await open({ inbox: two(), dropped: [refused('a.txt'), refused('b.doc')] });
    await act(() => core.drag('drop', ['/tmp/a.txt', '/tmp/b.doc']));
    expect(await screen.findByText(/^2 files weren’t added\./, { selector: '.band p' })).toBeInTheDocument();
  });

  it('shows a missing folder, and Try again asks for its state before anything else', async () => {
    const core = await open({ status: { state: 'missing', code: 'vaultMissing' }, inbox: [] });
    await screen.findByRole('heading', { name: 'Ligpit can’t find your folder.' });
    expect(screen.queryByRole('group', { name: 'Drawers' })).toBeNull();
    const retry = () => act(async () => fireEvent.click(screen.getByRole('button', { name: 'Try again' })));
    await retry();
    expect(core.called('vault_status')).toHaveLength(2);
    expect(core.called('vault_use_existing')).toEqual([]);
    screen.getByRole('heading', { name: 'Ligpit can’t find your folder.' });
    core.setStatus({ state: 'ready', code: null });
    await retry();
    await screen.findByText('Your desk is ready.');
    expect(core.called('vault_use_existing')).toEqual([]);
  });

  it('notices an unplugged drive, and its return, when the window is focused again', async () => {
    const core = await open({ inbox: two() });
    core.setStatus({ state: 'missing', code: 'vaultMissing' });
    await act(async () => fireEvent.focus(window));
    await screen.findByRole('heading', { name: 'Ligpit can’t find your folder.' });
    core.setStatus({ state: 'ready', code: null });
    await act(async () => fireEvent.focus(window));
    expect(await screen.findByRole('button', { name: /File it/ })).toBeInTheDocument();
  });

  it('writes the drawer’s text from the name the engine gave the file', async () => {
    const unnamed = fake(1, 'noText');
    unnamed.suggestion = { ...unnamed.suggestion, filename: '2026-12-22_paper.jpg', shelf: 'Important' };
    unnamed.view = { ...unnamed.view, filename: 'photo.jpg', path: 'Inbox/photo.jpg' };
    await open({ inbox: [unnamed] });
    await press('Enter');
    const last = () => document.querySelector('[data-shelf="Important"] .last');
    await waitFor(() => expect(last()).toHaveTextContent('Paper'));
    expect(last()).not.toHaveTextContent('photo');
  });

  it('tells unreadable settings apart from a missing folder', async () => {
    await open({ status: { state: 'error', code: 'settingsUnreadable', vault: null } });
    const card = await screen.findByRole('region', { name: 'Where should Ligpit keep your files?' });
    expect(within(card).getByText(/couldn’t read its settings/)).toBeInTheDocument();
  });

  it('tells an index error apart too', async () => {
    await open({ failures: { list_inbox: 'indexFailed' } });
    expect(await screen.findByRole('heading', { name: /couldn’t read its list of your papers/ })).toBeInTheDocument();
  });

  it('opens the About links by name and shows the plain failure line', async () => {
    const core = await open({ inbox: two() });
    fireEvent.click(screen.getByRole('button', { name: /^About Ligpit/ }));
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'Support Ligpit' }));
    });
    await waitFor(() => expect(core.called('open_link')).toEqual([{ link: 'support' }]));
    core.fail('open_link', 'openFailed');
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'See the source' }));
    });
    expect(await screen.findByText("Couldn't open your browser. You can copy the address.")).toBeVisible();
    expect(core.called('open_link')).toEqual([{ link: 'support' }, { link: 'source' }]);
  });
});

describe('arriving in a place', () => {
  it('puts the keyboard where the work starts, never on the way back', async () => {
    await open({ inbox: two() });
    await press('u');
    await waitFor(() => expect(document.querySelector('.coming')?.contains(document.activeElement), `coming: ${document.activeElement?.className}`).toBe(true));
    expect(document.activeElement?.closest('button')?.textContent ?? '').not.toContain('Back to desk');
    await press('Escape');
  });

  it('has the way back first in every shown header, as an open drawer does, and its own keys card', async () => {
    await open({ inbox: two() });
    await press('u');
    const head = await waitFor(() => document.querySelector('.placehead')!);
    expect(head.firstElementChild!.textContent).toContain('Back to desk');
    await press('?');
    expect(screen.getByRole('dialog', { name: 'Keys in Coming Up' })).toBeTruthy();
    await press('?');
    await act(async () => fireEvent.click(head.firstElementChild!));
  });

  it('shows Money with T and QR codes with Q in the header and on the keys card', async () => {
    await open({ inbox: two() });
    const money = screen.getByRole('button', { name: 'Money' });
    expect(money).toBeVisible();
    expect(money).toHaveAttribute('aria-keyshortcuts', 'T');
    const codes = screen.getByRole('button', { name: 'QR codes' });
    expect(codes).toBeVisible();
    await press('t');
    await waitFor(() => expect(document.querySelector('.money.mp')).not.toBeNull());
    await press('Escape');
    await waitFor(() => expect(document.querySelector('.money')).toBeNull());
    await press('?');
    const keys = await screen.findByRole('dialog', { name: 'Keys on the desk' });
    expect(keys).toHaveTextContent('Money');
    expect(keys).toHaveTextContent('QR codes');
    await press('Escape');
    await press('q');
    expect(await screen.findByRole('heading', { level: 1, name: 'QR codes' })).toBeVisible();
    expect(document.querySelector('.qr')).not.toBeNull();
  });
});

describe('a button that goes away when it is used', () => {
  const use = async (element: HTMLElement) => {
    element.focus();
    await act(async () => fireEvent.click(element));
  };
  const other = () => screen.getByRole('button', { name: /^Use .* instead$/ });

  it('hands the keyboard to File it after the other date is taken', async () => {
    await open({ inbox: [fake(1, 'doubtful')] });
    await use(other());
    expect(screen.getByRole('button', { name: /File it/ })).toHaveFocus();
  });

  it('hands it to the date while another word still needs a look', async () => {
    await open({ inbox: [fake(1, 'doubtful', { doubts: ['date', 'store'] })] });
    await use(other());
    expect(screen.getByRole('textbox', { name: 'Date' })).toHaveFocus();
  });

  it('hands it to the drawer when none is chosen, where 1 to 6 still work', async () => {
    await open({ inbox: [fake(1, 'doubtful', { shelf: undefined })] });
    await use(other());
    expect(screen.getByRole('button', { name: /Drawer not chosen$/ })).toHaveFocus();
  });

  it('goes on to File it after filling in by hand', async () => {
    await open({ inbox: [fake(1, 'reading')] });
    await use(screen.getByRole('button', { name: 'Fill it in by hand' }));
    await waitFor(() => expect(screen.getByRole('button', { name: /File it/ })).toHaveFocus());
  });

  it('returns it to the desk when a page is read again', async () => {
    await open({ inbox: [fake(1, 'unreadable')] });
    const again = screen.getByRole('button', { name: 'Read it again' });
    await use(again);
    await waitFor(() => expect(again).not.toBeInTheDocument());
    expect(document.querySelector('.win')).toHaveFocus();
  });

  it('returns it to the desk when the last paper is filed with the button', async () => {
    await open({ inbox: [fake(1, 'warranty')] });
    await use(screen.getByRole('button', { name: /File it/ }));
    await screen.findByText('Your desk is clear.');
    expect(document.querySelector('.win')).toHaveFocus();
  });

  it('returns it to the desk after a drawer opened with nothing focused', async () => {
    await open({ inbox: [fake(1, 'warranty')] });
    (document.activeElement as HTMLElement).blur();
    fireEvent.click(document.querySelector('.front')!);
    await screen.findByRole('button', { name: /Back to desk/ });
    // Once the drawer has listed its papers it places the keyboard itself.
    await screen.findByText('Nothing in Receipts yet.');
    await press('Escape');
    expect(document.querySelector('.win')).toHaveFocus();
  });
});

describe('what a new person trips over', () => {
  it('does not say a waiting paper is saved already', async () => {
    await open({ inbox: two() });
    expect(document.querySelector('.saved')).toHaveTextContent(/^Will be saved as /);
  });

  it('closes the list of drawers when search opens over it', async () => {
    await open({ inbox: two() });
    await act(async () => fireEvent.click(document.querySelector('.say .chip')!));
    expect(screen.getByRole('menu')).toBeInTheDocument();
    await press('k', { metaKey: true });
    expect(screen.getByRole('dialog', { name: 'Search' })).toBeInTheDocument();
    expect(screen.queryByRole('menu')).toBeNull();
  });

  it('calls a waiting paper in search what the desk calls it', async () => {
    await open({ inbox: two() });
    const onDesk = screen.getByRole('button', { name: /^Look closer at / }).getAttribute('aria-label')!.replace('Look closer at ', '');
    await press('k', { metaKey: true });
    await act(async () => void fireEvent.change(screen.getByRole('combobox'), { target: { value: 'records' } }));
    const first = await within(screen.getByRole('listbox', { name: 'Results' })).findAllByRole('option');
    expect(first[0]).toHaveTextContent(onDesk);
  });
});

describe('QR codes does not take the keyboard from what opened over it', () => {
  const holdNextTimer = () => {
    const original = globalThis.setTimeout;
    let held: (() => void) | null = null;
    const spy = vi.spyOn(globalThis, 'setTimeout').mockImplementation(((handler: TimerHandler, timeout?: number, ...args: unknown[]) => {
      if ((timeout === undefined || timeout === 0) && typeof handler === 'function') {
        held = () => handler(...args);
        return 1 as unknown as ReturnType<typeof setTimeout>;
      }
      return original(handler, timeout, ...args);
    }) as typeof setTimeout);
    return { release: () => held, restore: () => spy.mockRestore() };
  };

  it('does not steal focus from Search opened before the QR field timer runs', async () => {
    installFakeCore({ inbox: two(), qr: sampleCodes() });
    render(<App />);
    await screen.findByRole('group', { name: 'Drawers' });
    const timer = holdNextTimer();
    await press('q');
    timer.restore();
    await press('k', { metaKey: true });
    const search = screen.getByRole('combobox', { name: 'Search names and words' });
    expect(search).toHaveFocus();
    const release = timer.release();
    await act(async () => { release?.(); await Promise.resolve(); });
    expect(search).toHaveFocus();
  });

  it('does not steal focus from About opened before the QR field timer runs', async () => {
    installFakeCore({ inbox: two(), qr: sampleCodes() });
    render(<App />);
    await screen.findByRole('group', { name: 'Drawers' });
    const timer = holdNextTimer();
    await press('q');
    timer.restore();
    fireEvent.click(screen.getByRole('button', { name: /^About Ligpit/ }));
    const about = await waitFor(() => {
      const found = document.querySelector<HTMLElement>('.about');
      if (!found) throw new Error('about not open');
      return found;
    });
    await act(async () => { about.focus(); });
    expect(about.contains(document.activeElement)).toBe(true);
    const release = timer.release();
    await act(async () => { release?.(); await Promise.resolve(); });
    expect(about.contains(document.activeElement)).toBe(true);
    expect(document.activeElement).not.toHaveClass('qr-find');
  });

  it('does not steal focus from the preview opened over the QR screen', async () => {
    installFakeCore({ inbox: two(), qr: sampleCodes() });
    render(<App />);
    await screen.findByRole('group', { name: 'Drawers' });
    const timer = holdNextTimer();
    await press('q');
    timer.restore();
    await press('k', { metaKey: true });
    const search = screen.getByRole('combobox', { name: 'Search names and words' });
    await act(async () => {
      fireEvent.change(search, { target: { value: 'IMG_4801' } });
    });
    const searchLayer = screen.getByRole('dialog', { name: 'Search' });
    const option = (await within(searchLayer).findAllByRole('option'))[0]!;
    fireEvent.click(option);
    const preview = await waitFor(() => {
      const found = document.querySelector<HTMLElement>('.preview');
      if (!found) throw new Error('preview not open');
      return found;
    });
    expect(preview.contains(document.activeElement)).toBe(true);
    const release = timer.release();
    await act(async () => { release?.(); await Promise.resolve(); });
    expect(preview.contains(document.activeElement)).toBe(true);
    expect(document.activeElement).not.toHaveClass('qr-find');
  });
});

describe('search and drops for QR codes', () => {
  it('opens a found code picture in QR codes, not in a preview', async () => {
    installFakeCore({ qr: sampleCodes() });
    render(<App />);
    await screen.findByRole('group', { name: 'Drawers' });
    await press('k', { metaKey: true });
    const search = screen.getByRole('combobox', { name: 'Search names and words' });
    await act(async () => {
      fireEvent.change(search, { target: { value: 'school' } });
    });
    const layer = screen.getByRole('dialog', { name: 'Search' });
    const option = (await within(layer).findAllByRole('option'))[0]!;
    await act(async () => fireEvent.click(option));
    expect(await screen.findByRole('heading', { level: 1, name: 'QR codes' })).toBeVisible();
    expect(document.querySelector('.preview')).toBeNull();
    await waitFor(() => expect(document.querySelector('.qr-say')?.textContent).toContain('This is a link from Sample School.'));
    await waitFor(() => expect(document.querySelector('.qr-row[aria-current="true"]')?.textContent).toContain('Sample School'));
  });

  it('sorts a mixed drop into QR Codes and says both counts truthfully, with undo_import and Undo', async () => {
    const codes = sampleCodes().slice(0, 2);
    const paper = fake(7, 'receipt');
    const dropped = [
      ...codes.map((code, index) => ({
        sourceName: `code-${index}.png`,
        status: 'imported' as const,
        path: code.record.last_known_rel_path,
        duplicateOf: null,
        id: 910001 + index,
        sha256: code.record.sha256,
        bytes: 1024,
        code: null,
        message: null,
        inQrCodes: true,
      })),
      {
        sourceName: 'receipt.jpg',
        status: 'imported' as const,
        path: paper.view.path,
        duplicateOf: null,
        id: paper.view.id,
        sha256: paper.view.sha256,
        bytes: 1024,
        code: null,
        message: null,
        inQrCodes: false,
      },
    ];
    const core = installFakeCore({ inbox: [paper], qr: codes, dropped });
    render(<App />);
    await screen.findByRole('group', { name: 'Drawers' });
    await act(() => core.drag('drop', ['/made-up/a.png', '/made-up/b.png', '/made-up/receipt.jpg']));
    const sorted = await screen.findByRole('dialog', { name: /2 screenshots sorted, 1 paper added to your desk/ });
    expect(sorted).toBeVisible();
    expect(screen.getByRole('button', { name: /Undo all 3/ })).toBeTruthy();
    expect(core.called('qr_keep')).toEqual([]);
    await act(async () => fireEvent.click(screen.getByRole('button', { name: /Undo all 3/ })));
    await waitFor(() => expect(core.called('undo_import')).toEqual([{ ids: [910001, 910002, 7] }]));
    expect((await screen.findAllByText('Undone. 2 screenshots and 1 paper were taken back.')).length).toBeGreaterThan(0);
  });
});
