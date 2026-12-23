import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { clearMocks } from '@tauri-apps/api/mocks';
import { afterEach, describe, expect, it } from 'vitest';
import App from '../../App';
import { installFakeCore, type Scenario } from '../../dev/fakeCore';
import { fake } from '../../dev/papers';
import type { FileView } from '../../lib/ipc';
import { snippetParts } from './snippet';

afterEach(() => {
  cleanup();
  clearMocks();
});

async function open(scenario: Scenario = { inbox: [fake(1, 'warranty'), fake(2, 'receipt')] }) {
  const core = installFakeCore(scenario);
  render(<App />);
  await screen.findByRole('button', { name: /File it/ });
  return core;
}
const press = (key: string, extra: Partial<KeyboardEventInit> = {}) =>
  act(async () => {
    fireEvent.keyDown(document.activeElement ?? window, { key, ...extra });
  });
const type = (value: string) => fireEvent.change(screen.getByRole('combobox'), { target: { value } });

describe('search', () => {
  it('reads a snippet as text, never as markup', () => {
    expect(snippetParts('&lt;b&gt; <mark>tea</mark> <img src=x>')).toEqual([
      { text: '<b> ', marked: false },
      { text: 'tea', marked: true },
      { text: ' <img src=x>', marked: false },
    ]);
  });

  it('joins marked words that only a space separates', () => {
    expect(snippetParts('<mark>Water</mark> <mark>Water</mark>, <mark>bill</mark>')).toEqual([
      { text: 'Water Water', marked: true },
      { text: ', ', marked: false },
      { text: 'bill', marked: true },
    ]);
  });

  it('finds as you type, opens with Enter, and Escape goes back step by step', async () => {
    const core = await open();
    await press('k', { metaKey: true });
    const field = screen.getByRole('combobox');
    expect(field).toHaveFocus();
    type('records');
    await screen.findByRole('group', { name: 'Words inside' });
    await waitFor(() => expect(core.called('search')).toEqual([{ query: 'records' }]));
    await press('ArrowDown');
    await press('Enter');
    await screen.findByRole('dialog', { name: /\.(pdf|jpg)$/ });
    await press('Escape');
    expect(screen.getByRole('combobox')).toHaveFocus();
    await press('Escape');
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(core.filed).toHaveLength(0);
  });

  it('offers what was filed last before any typing, with pictures, and keeps the words', async () => {
    await open();
    await press('Enter');
    await press('k', { metaKey: true });
    const recent = within(await screen.findByRole('group', { name: 'Recent' }));
    await waitFor(() => expect(recent.getByRole('option')).toHaveTextContent(/Hedge trimmer warranty/));
    await waitFor(() => expect(document.querySelector('.hit-thumb .page')).not.toBeNull());
    type('records');
    await screen.findByRole('group', { name: 'Words inside' });
    await press('Escape');
    await press('k', { metaKey: true });
    const field = screen.getByRole<HTMLInputElement>('combobox');
    expect(field.value).toBe('records');
    expect([field.selectionStart, field.selectionEnd]).toEqual([0, 7]);
  });

  it('shows papers from recent_filings before typing, not only this session', async () => {
    const saved = fake(77, 'warranty');
    const filed: FileView = {
      ...saved.view,
      id: 77,
      path: 'Warranties/2026/2028-03-04_Harbourside_hedge-trimmer_warranty.pdf',
      filename: '2028-03-04_Harbourside_hedge-trimmer_warranty.pdf',
      shelf: 'Warranties',
      year: 2026,
      date: '2026-03-04',
      store: 'Harbourside',
      item: 'hedge trimmer',
    };
    const core = await open({ inbox: [fake(2, 'receipt')], recent: [filed] });
    await press('k', { metaKey: true });
    await waitFor(() => expect(core.called('recent_filings')).toEqual([{ limit: 6 }]));
    const recent = within(await screen.findByRole('group', { name: 'Recent' }));
    expect(recent.getByRole('option')).toHaveTextContent(/Hedge trimmer warranty/);
  });

  it('says in a recent row and the preview when this copy cannot open PDFs', async () => {
    const sentence = 'This copy of Ligpit can’t open PDFs.';
    await open({ inbox: [fake(1, 'warranty')], failures: { get_page_image: 'pdfUnavailable' } });
    await press('Enter');
    await press('k', { metaKey: true });
    const recent = within(await screen.findByRole('group', { name: 'Recent' }));
    const row = recent.getByRole('option');
    await waitFor(() => expect(row).toHaveTextContent(sentence));
    expect(within(row).getByRole('img', { name: sentence })).toBeInTheDocument();
    await press('Enter');
    const dialog = await screen.findByRole('dialog', { name: /\.(pdf|jpg)$/ });
    await waitFor(() => expect(within(dialog).getByText(sentence)).toBeInTheDocument());
    expect(within(dialog).getByRole('img', { name: sentence })).toBeInTheDocument();
  });

  it('drops an old answer, and says when nothing matches or search fails', async () => {
    const core = await open();
    await press('k', { ctrlKey: true });
    const release = core.hold('search');
    type('harbour');
    await waitFor(() => expect(core.called('search')).toHaveLength(1));
    type('zzzz');
    await act(async () => release());
    expect(await screen.findByText('No files match “zzzz”. Try fewer words, or part of a name.')).toBeInTheDocument();
    expect(within(screen.getByRole('dialog')).queryByRole('option')).toBeNull();
    core.fail('search', 'searchFailed');
    type('tea');
    expect(await screen.findByText(/^Search isn’t ready\./)).toBeInTheDocument();
  });
});

describe('an open drawer', () => {
  it('lists what is in it, opens one with Enter, and Escape goes back to the desk', async () => {
    const core = await open();
    await press('Enter');
    await act(async () => fireEvent.click(screen.getByRole('button', { name: /^Open Warranties/ })));
    const row = await screen.findByRole('option', { name: /warranty/i });
    await waitFor(() => expect(core.called('list_shelf')).toEqual([{ shelf: 'Warranties' }]));
    await waitFor(() => expect(row).toHaveFocus());
    expect(screen.getByRole('button', { name: /^Open Warranties/ })).toHaveAccessibleName(/Open now$/);
    // The open drawer's own number does nothing.
    await press('2');
    await press('Enter');
    await screen.findByRole('dialog');
    await press('Escape');
    await waitFor(() => expect(screen.getByRole('option', { name: /warranty/i })).toHaveFocus());
    await press('Escape');
    expect(await screen.findByRole('button', { name: /File it/ })).toBeInTheDocument();
    expect(core.filed).toHaveLength(1);
  });

  it('holds as many made-up papers as the drawer counts', async () => {
    await open({ inbox: [fake(1, 'warranty')], shelves: [[0, null], [0, null], [19, null]] });
    await act(async () => fireEvent.click(screen.getByRole('button', { name: /^Open Bills/ })));
    await screen.findByText('19 papers');
    expect(within(screen.getByRole('listbox', { name: 'Papers in Bills' })).getAllByRole('option')).toHaveLength(19);
  });

  it('says when a drawer is empty', async () => {
    await open();
    await act(async () => fireEvent.click(screen.getByRole('button', { name: /^Open Medical/ })));
    expect(await screen.findByText('Nothing in Medical yet.')).toBeInTheDocument();
  });
});

describe('the large preview', () => {
  it('opens with Space, turns pages, zooms, shows the text, and closes back to the desk', async () => {
    const core = await open({ inbox: [fake(1, 'warranty')], pageCount: 3 });
    await press(' ');
    const look = within(screen.getByRole('dialog'));
    await look.findByText('Page 1 of 3');
    await press('ArrowRight');
    look.getByText('Page 2 of 3');
    await press('+');
    screen.getByText('150%');
    await act(async () => fireEvent.click(screen.getByRole('button', { name: 'Show the text' })));
    await waitFor(() => expect(document.querySelector('pre')).toHaveTextContent('Harbourside'));
    await waitFor(() => expect(core.called('get_preview_text')).toEqual([{ id: 1 }]));
    await press('Escape');
    expect(screen.queryByRole('dialog')).toBeNull();
    await press('Enter');
    expect(core.filed).toHaveLength(1);
  });
});
