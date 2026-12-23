import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import * as ipc from '../../lib/ipc';
import { FolderNotices } from './FolderNotices';

const found = (recovery: ipc.VaultIssue[]) =>
  vi.spyOn(ipc, 'vaultStatus').mockResolvedValue({ state: 'ready', vault: '/made-up/Vault', syncKind: null, code: null, message: null, recovery });
const papers = (n: number) => Array.from({ length: n }, (_, i): ipc.VaultIssue => ({ kind: 'migrationFailed', relPath: `Bills/bill-${i}.pdf`, detail: '' }));
const newer: ipc.VaultIssue = { kind: 'newerMetadata', relPath: `.ligpit/metadata/${'cd'.repeat(32)}.json`, detail: '' };

beforeEach(() => {
  localStorage.clear();
  vi.spyOn(ipc, 'onFileDrop').mockResolvedValue(() => {});
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

it('shows nothing when there is nothing to act on', async () => {
  const status = found([{ kind: 'invalidMetadataName', relPath: '.ligpit/metadata/x', detail: '' }]);
  const { container } = render(<FolderNotices vault="/made-up/Vault" />);
  await vi.waitFor(() => expect(status).toHaveBeenCalled());
  expect(container).toBeEmptyDOMElement();
});

it('opens from the tag, closes on Escape, and does not let keys reach the desk', async () => {
  found([newer]);
  const outside = vi.fn();
  window.addEventListener('keydown', outside);
  render(<FolderNotices vault="/made-up/Vault" />);
  fireEvent.click(await screen.findByRole('button', { name: '1 note about your folder' }));
  const sheet = screen.getByRole('dialog', { name: 'About your folder' });
  expect(sheet).toHaveFocus();
  fireEvent.keyDown(sheet, { key: 'Enter' });
  fireEvent.keyDown(sheet, { key: 'Escape' });
  expect(screen.queryByRole('dialog')).toBeNull();
  expect(outside).not.toHaveBeenCalled();
  window.removeEventListener('keydown', outside);
});

it('dismisses one note, then the last, and they stay away', async () => {
  found([newer, ...papers(6)]);
  const first = render(<FolderNotices vault="/made-up/Vault" />);
  fireEvent.click(await screen.findByRole('button', { name: '2 notes about your folder' }));
  expect(screen.getAllByRole('listitem')).toHaveLength(4);
  fireEvent.click(screen.getByRole('button', { name: 'Show all 6' }));
  expect(screen.getAllByRole('listitem')).toHaveLength(6);
  expect(screen.getByRole('dialog')).toHaveFocus();
  fireEvent.click(screen.getAllByRole('button', { name: 'Dismiss' })[0]!);
  expect(screen.getByRole('dialog')).toHaveFocus();
  fireEvent.click(screen.getByRole('button', { name: 'Dismiss' }));
  expect(screen.queryByRole('dialog')).toBeNull();
  expect(screen.queryByRole('button')).toBeNull();
  first.unmount();

  const again = found([newer, ...papers(6)]);
  render(<FolderNotices vault="/made-up/Vault" />);
  await vi.waitFor(() => expect(again).toHaveBeenCalled());
  expect(screen.queryByRole('button')).toBeNull();
});
