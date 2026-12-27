import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { clearMocks } from '@tauri-apps/api/mocks';
import { afterEach, expect, it, vi } from 'vitest';
import App from '../../App';
import { installFakeCore } from '../../dev/fakeCore';
import { fake } from '../../dev/papers';
import type { RealUpdateSource } from './real';
import { START } from './state';

afterEach(() => {
  cleanup();
  clearMocks();
});

const source = () => ({
  getState: () => START,
  subscribe: () => () => {},
  send: () => {},
  setContext: vi.fn<RealUpdateSource['setContext']>(),
});

it('stops waiting for a paper that moved but could not be checked, so a restart can happen', async () => {
  const core = installFakeCore({ inbox: [fake(1, 'receipt')] });
  core.fail('file_file', 'moveFailed', 'This file moved, but its details couldn’t be checked.');
  const updates = source();
  render(<App updates={updates as unknown as RealUpdateSource} />);
  fireEvent.click(await screen.findByRole('button', { name: /File it/ }));
  await screen.findByText('This file moved, but its details couldn’t be checked.', { selector: '.slip' });
  await waitFor(() => expect(updates.setContext.mock.lastCall![0]).toMatchObject({ filing: false, papersBusy: false }));
});
