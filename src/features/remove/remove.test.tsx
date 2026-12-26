import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { clearMocks } from '@tauri-apps/api/mocks';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import App from '../../App';
import { installFakeCore, type Scenario } from '../../dev/fakeCore';
import { fake } from '../../dev/papers';

const ready = vi.hoisted(() => ({ now: true }));
vi.mock('./ready', () => ({ canRemove: () => ready.now }));
beforeEach(() => {
  ready.now = true;
});

afterEach(() => {
  cleanup();
  clearMocks();
});

async function open(extra: Scenario = {}) {
  const core = installFakeCore({ inbox: [fake(1, 'warranty'), fake(2, 'receipt')], ...extra });
  render(<App />);
  await screen.findByRole('button', { name: /File it/ });
  return core;
}
const press = (key: string, extra: Partial<KeyboardEventInit> = {}) =>
  act(async () => {
    fireEvent.keyDown(document.activeElement ?? window, { key, ...extra });
  });
const question = () => screen.queryByRole('alertdialog');
const confirm = () => screen.getByRole('button', { name: /^Move to / });

describe('removing a paper', () => {
  it('is not offered where the core cannot remove yet', async () => {
    ready.now = false;
    await open();
    expect(document.querySelector('[data-remove]')).toBeNull();
    await press('r');
    expect(question()).toBeNull();
    await press('?');
    expect(await screen.findByRole('dialog', { name: 'Keys on the desk' })).toBeTruthy();
    expect(screen.queryByText('Removing')).toBeNull();
  });

  it('asks first, with the keyboard on keeping it, and Enter removes nothing', async () => {
    const core = await open();
    await press('r');
    await screen.findByRole('alertdialog');
    const keep = screen.getByRole('button', { name: 'Keep it' });
    expect(keep).toHaveFocus();
    await press('Enter', { repeat: true });
    await act(async () => keep.click());
    expect(question()).toBeNull();
    expect(core.called('remove_file')).toEqual([]);
    expect(core.filed).toEqual([]);
  });

  it('does not answer a double click, and takes R only as a plain key', async () => {
    const core = await open();
    await press('r', { metaKey: true });
    await press('r', { repeat: true });
    expect(question()).toBeNull();
    await press('Delete');
    await screen.findByRole('alertdialog');
    await act(async () => void fireEvent.click(confirm(), { detail: 2 }));
    expect(core.called('remove_file')).toEqual([]);
  });

  it('moves a waiting paper out and puts it back with Undo', async () => {
    const core = await open();
    await press('r');
    await screen.findByRole('alertdialog');
    await act(async () => confirm().click());
    await screen.findByText(/^Copy moved to the /, { selector: '.slip' });
    expect(core.inbox()).toEqual([2]);
    await press('z', { metaKey: true });
    await waitFor(() => expect(core.inbox()).toEqual([1, 2]));
    await screen.findByText('Put back.', { selector: '.slip' });
    expect(document.querySelector('.stage .sheet')!.getAttribute('aria-label')).toMatch(/warranty/i);
  });

  it('says other words for a file Ligpit did not copy in, and for a second copy', async () => {
    const twin = fake(2, 'warranty');
    twin.view.sha256 = fake(1, 'warranty').view.sha256;
    await open({ inbox: [fake(1, 'warranty'), twin], onlyCopy: [1] });
    await press('r');
    await screen.findByRole('alertdialog');
    expect(question()).toHaveTextContent('so it may be the only one');
    expect(question()).toHaveTextContent('Another copy of this paper stays');
    expect(question()).not.toHaveTextContent('is not touched');
  });

  it('removes nothing where there is no Trash, and says so', async () => {
    const core = await open({ noTrash: true });
    await press('r');
    await screen.findByRole('alertdialog');
    expect(question()).toHaveTextContent('nothing was removed');
    expect(screen.queryByRole('button', { name: /^Move to / })).toBeNull();
    expect(core.inbox()).toEqual([1, 2]);
  });

  it('says so if the Trash is refused only on the yes', async () => {
    const core = await open();
    core.fail('remove_file', 'noTrash');
    await press('r');
    await screen.findByRole('alertdialog');
    await act(async () => confirm().click());
    await waitFor(() => expect(question()).toHaveTextContent('nothing was removed'));
    expect(core.inbox()).toEqual([1, 2]);
  });

  it('removes a filed paper from its drawer and Undo puts it back there', async () => {
    const core = await open({ shelves: [[2, 'x.pdf'], [0, null], [0, null], [0, null], [0, null], [0, null]] });
    await act(async () => document.querySelector<HTMLElement>('[data-shelf="Receipts"] button, button[data-shelf="Receipts"]')!.click());
    await waitFor(() => expect(screen.getAllByRole('option')).toHaveLength(2));
    await press('r');
    await screen.findByRole('alertdialog');
    await act(async () => confirm().click());
    await waitFor(() => expect(screen.getAllByRole('option')).toHaveLength(1));
    await press('z', { metaKey: true });
    await waitFor(() => expect(screen.getAllByRole('option')).toHaveLength(2));
    expect(core.called('restore_removed')).toHaveLength(1);
    expect(core.called('undo_filing')).toEqual([]);
  });

  it('after filing and removing, Undo takes back the removal first and the filing next', async () => {
    const core = await open({ inbox: [fake(1, 'warranty'), fake(2, 'receipt'), fake(3, 'bill')] });
    await press('Enter');
    await press('r');
    await screen.findByRole('alertdialog');
    await act(async () => confirm().click());
    await screen.findByText(/^Copy moved to the /, { selector: '.slip' });
    await press('z', { metaKey: true });
    await waitFor(() => expect(core.called('restore_removed')).toEqual([{ id: 2 }]));
    expect(core.called('undo_filing')).toEqual([]);
    await press('z', { metaKey: true });
    await waitFor(() => expect(core.called('undo_filing')).toEqual([{ id: 1 }]));
  });

  it('keeps the keyboard in the question when the yes button goes, so Enter files nothing', async () => {
    const core = await open();
    core.fail('remove_file', 'noTrash');
    await press('r');
    await screen.findByRole('alertdialog');
    act(() => confirm().focus());
    await act(async () => confirm().click());
    await waitFor(() => expect(question()).toHaveTextContent('nothing was removed'));
    expect(question()!.contains(document.activeElement)).toBe(true);
    await press('Enter');
    expect(core.filed).toEqual([]);
  });

  it('cannot be called off once yes was said and the removal is running', async () => {
    const core = await open();
    const release = core.hold('remove_file');
    await press('r');
    await screen.findByRole('alertdialog');
    await act(async () => confirm().click());
    await press('Escape');
    await act(async () => screen.getByRole('button', { name: 'Keep it' }).click());
    await act(async () => void fireEvent.mouseDown(document.querySelector('.remove-scrim')!));
    expect(question()).not.toBeNull();
    await act(async () => release());
    await waitFor(() => expect(question()).toBeNull());
    expect(core.inbox()).toEqual([2]);
  });

  it.each(['keys-card', 'fn-sheet'])('asks nothing while %s is open', async (sheet) => {
    await open();
    const over = document.body.appendChild(document.createElement('div'));
    over.className = sheet;
    await press('r');
    await press('Delete');
    await act(async () => {});
    expect(question()).toBeNull();
    over.remove();
  });
});

it('returns focus to the Remove button after keeping the paper', async () => {
  await open();
  const remove = document.querySelector<HTMLElement>('.stage [data-remove]')!;
  remove.focus();
  await press('r');
  await screen.findByRole('alertdialog');
  await act(async () => screen.getByRole('button', { name: 'Keep it' }).click());
  await waitFor(() => expect(question()).toBeNull());
  expect(remove).toHaveFocus();
});

it('keeps the keyboard on the desk after removing a paper', async () => {
  await open();
  await press('r');
  await screen.findByRole('alertdialog');
  await act(async () => confirm().click());
  await waitFor(() => expect(question()).toBeNull());
  await waitFor(() => expect(document.activeElement).not.toBe(document.body));
  expect(document.activeElement).not.toBe(document.documentElement);
  expect(document.querySelector('.win')?.contains(document.activeElement)).toBe(true);
});

it('announces the plain answer when the bin is refused only on the yes', async () => {
  const core = await open();
  core.fail('remove_file', 'noTrash');
  await press('r');
  await screen.findByRole('alertdialog');
  await act(async () => confirm().click());
  await waitFor(() => expect(question()).toHaveTextContent('nothing was removed'));
  await waitFor(() => expect(document.querySelector('[aria-live="polite"]')).toHaveTextContent(/nothing was removed/));
});

it('says it is removing while the removal is running and keeps the keyboard in the question', async () => {
  const core = await open();
  const release = core.hold('remove_file');
  await press('r');
  await screen.findByRole('alertdialog');
  const move = confirm();
  move.focus();
  await act(async () => fireEvent.click(move));
  await waitFor(() => expect(question()).toHaveAttribute('aria-busy', 'true'));
  expect(question()).toHaveTextContent('Removing…');
  expect(move).toHaveFocus();
  await act(async () => release());
  await waitFor(() => expect(question()).toBeNull());
});
