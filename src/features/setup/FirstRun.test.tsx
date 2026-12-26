import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { clearMocks } from '@tauri-apps/api/mocks';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { installFakeCore, type Scenario } from '../../dev/fakeCore';
import { FirstRun } from './FirstRun';

afterEach(() => {
  cleanup();
  clearMocks();
});

async function open(scenario: Scenario = {}) {
  const core = installFakeCore(scenario);
  const done = vi.fn();
  render(<FirstRun onDone={done} />);
  await waitFor(() => expect(document.querySelector('.pathbox')?.textContent).toBe('/made-up/Documents/Ligpit Vault'));
  await act(async () => {});
  return { core, done };
}

const click = (name: string) => act(async () => fireEvent.click(screen.getByRole('button', { name })));

describe('FirstRun', () => {
  it('asks one question with a path in Documents, and Continue has focus', async () => {
    const { core, done } = await open();
    expect(screen.getByRole('heading', { name: 'Where should Ligpit keep your files?' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Continue' })).toHaveFocus();
    const folders = within(screen.getByRole('list', { name: 'Folders for your papers' })).getAllByRole('listitem');
    expect(folders.map((item) => item.textContent)).toEqual(['Receipts', 'Warranties', 'Bills', 'IDs', 'Medical', 'Important']);
    await click('Continue');
    await waitFor(() => expect(core.called('vault_choose')).toEqual([{ path: '/made-up/Documents/Ligpit Vault' }]));
    await waitFor(() => expect(done).toHaveBeenCalledWith('/made-up/Documents/Ligpit Vault', null));
  });

  it('uses the folder picker, and cancelling keeps the value', async () => {
    const { core } = await open({ picked: null });
    await click('Choose another folder');
    expect(document.querySelector('.pathbox')).toHaveTextContent('/made-up/Documents/Ligpit Vault');
    await waitFor(() => expect(core.called('plugin:dialog|open')).toHaveLength(1));
  });

  it('explains a synced folder before Continue is pressed', async () => {
    const { core, done } = await open({ syncKind: 'OneDrive' });
    expect(await screen.findByText(/This folder syncs with OneDrive\. That works well\./)).toBeInTheDocument();
    expect(core.called('vault_choose')).toEqual([]);
    await click('Continue');
    await waitFor(() => expect(done).toHaveBeenCalledWith('/made-up/Documents/Ligpit Vault', 'OneDrive'));
  });

  const path = '/made-up/Documents/Ligpit Vault';

  it('says a folder already has files', async () => {
    await open({ folders: { [path]: { exists: true, hasFiles: true } } });
    expect(await screen.findByText(/^This folder already has files\. Ligpit will leave them where they are/)).toHaveTextContent('It reads what is in Inbox, the six drawers and QR Codes.');
    expect(screen.queryByText(/searchable/)).toBeNull();
    expect(screen.getByRole('button', { name: 'Use this folder' })).toBeEnabled();
  });

  it('says a folder is already a Ligpit folder', async () => {
    await open({ folders: { [path]: { exists: true, isVault: true, hasFiles: true } } });
    expect(await screen.findByText(/^This is already a Ligpit folder\./)).toBeInTheDocument();
    expect(screen.queryByText(/already has files/)).toBeNull();
    expect(screen.queryByText(/called Inbox/)).toBeNull();
    expect(screen.queryByRole('list', { name: 'Folders for your papers' })).toBeNull();
    expect(screen.getByRole('button', { name: 'Use this folder' })).toBeEnabled();
  });

  it('will not continue with a folder it cannot write to, and says why', async () => {
    const { core } = await open({ folders: { [path]: { writable: false } } });
    expect(await screen.findByRole('alert')).toHaveTextContent('Ligpit can’t save to this folder. Choose another one.');
    expect(screen.getByRole('button', { name: 'Continue' })).toBeDisabled();
    expect(core.called('vault_choose')).toEqual([]);
  });

  it('still says so if the folder turns out unwritable on Continue', async () => {
    await open({ failures: { vault_choose: 'vaultUnavailable' } });
    await click('Continue');
    await waitFor(() => expect(screen.getByRole('alert')).toHaveTextContent('Ligpit can’t save to this folder. Choose another one.'));
    expect(screen.getByRole('button', { name: 'Continue' })).toBeDisabled();
  });

  it('never shows the answer about a folder that is no longer chosen', async () => {
    const core = installFakeCore({ picked: '/made-up/Other', folders: { [path]: { writable: false, syncKind: 'OneDrive' } } });
    const release = core.hold('vault_inspect');
    render(<FirstRun onDone={vi.fn()} />);
    await waitFor(() => expect(document.querySelector('.pathbox')?.textContent).toBe(path));
    expect(screen.getByRole('button', { name: 'Continue' })).toBeDisabled();
    await click('Choose another folder');
    await act(async () => release());
    await waitFor(() => expect(document.querySelector('.pathbox')?.textContent).toBe('/made-up/Other'));
    expect(screen.queryByRole('alert')).toBeNull();
    expect(screen.queryByText(/OneDrive/)).toBeNull();
    await waitFor(() => expect(screen.getByRole('button', { name: 'Continue' })).toBeEnabled());
  });

  it('offers breaks after each slash or backslash, and keeps the path whole to copy', async () => {
    const pathOnWindows = 'C:\\Users\\Sam\\Documents\\Ligpit Vault';
    installFakeCore({ documents: 'C:\\Users\\Sam\\Documents' });
    render(<FirstRun onDone={vi.fn()} />);
    await waitFor(() => expect(document.querySelector('.pathbox')?.textContent).toBe(pathOnWindows));
    const box = document.querySelector('.pathbox')!;
    expect(box.textContent).toBe(pathOnWindows);
    expect([...box.querySelectorAll('wbr')]).toHaveLength(4);
    for (const piece of box.querySelectorAll('wbr')) {
      expect((piece.previousSibling?.textContent ?? '').slice(-1)).toMatch(/[\\/]/);
    }
    cleanup();
    installFakeCore({ documents: '/made-up/OneVeryLongFolderNameThatCannotFitOnOneLine' });
    render(<FirstRun onDone={vi.fn()} />);
    const unixPath = '/made-up/OneVeryLongFolderNameThatCannotFitOnOneLine/Ligpit Vault';
    await waitFor(() => expect(document.querySelector('.pathbox')?.textContent).toBe(unixPath));
    const unixBox = document.querySelector('.pathbox')!;
    expect(unixBox.textContent).toBe(unixPath);
    expect([...unixBox.querySelectorAll('wbr')]).toHaveLength(3);
  });

  it('puts focus on the way out, and mentions a drive, when a folder that is not there cannot be made', async () => {
    await open({ folders: { '/made-up/Documents/Ligpit Vault': { writable: false, exists: false } } });
    expect(screen.getByRole('button', { name: 'Choose another folder' })).toHaveFocus();
    expect(screen.getByText(/check that the drive is plugged in/)).toBeInTheDocument();
  });
});

describe('the folder, for a screen reader', () => {
  it('is in the description of Continue', async () => {
    await open();
    expect(screen.getByRole('button', { name: 'Continue' })).toHaveAccessibleDescription('/made-up/Documents/Ligpit Vault');
  });
});
