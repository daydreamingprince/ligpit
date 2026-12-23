import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { clearMocks } from '@tauri-apps/api/mocks';
import { afterEach, describe, expect, it, vi } from 'vitest';
import App from './App';
import { installFakeCore } from './dev/fakeCore';
import { many } from './dev/papers';

afterEach(() => {
  cleanup();
  clearMocks();
  vi.restoreAllMocks();
});

describe('the pile', () => {
  it('is sized for the window when the desk started empty', async () => {
    vi.spyOn(Element.prototype, 'clientHeight', 'get').mockReturnValue(900);
    const core = installFakeCore({ inbox: [] });
    render(<App />);
    await waitFor(() => expect(document.querySelector('.clear')).not.toBeNull());
    // Five papers are large entries in a tall window, and rows in the size assumed before measuring.
    many(4).forEach(core.add);
    await act(() => core.drag('drop', ['/x/a.jpg']));
    await waitFor(() => expect(document.querySelector('.pile-list')).not.toBeNull());
    expect(document.querySelector('.pile-list')!.className).toContain('big');
  });
});

describe('a drop while search is open', () => {
  it('closes it so the answer can be seen', async () => {
    const core = installFakeCore({ inbox: many(1) });
    render(<App />);
    await waitFor(() => expect(document.querySelector('.desk')).not.toBeNull());
    await act(async () => {
      fireEvent.keyDown(window, { key: 'k', metaKey: true });
    });
    expect(document.querySelector('.search')).not.toBeNull();
    await act(() => core.drag('drop', ['/x/a.jpg']));
    await waitFor(() => expect(document.querySelector('.search')).toBeNull());
  });
});

describe('Show it, after the waiting paper was filed', () => {
  it('opens the paper where it is now', async () => {
    const core = installFakeCore({
      inbox: many(1),
      dropped: [{ sourceName: 'a.jpg', status: 'duplicate', path: 'Inbox/a.jpg', duplicateOf: 'Inbox/a.jpg', id: 1, code: null, message: null }],
    });
    render(<App />);
    await screen.findByRole('button', { name: /File it/ });
    await act(() => core.drag('drop', ['/x/a.jpg']));
    await screen.findByRole('button', { name: 'Show a.jpg' });
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: /File it/ }));
    });
    // The notice now names the file as it was saved, not as it was dropped.
    expect(screen.queryByRole('button', { name: 'Show a.jpg' })).toBeNull();
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: /^Show \d{4}-\d\d-\d\d_.+\.\w+$/ }));
    });
    expect(document.querySelector('.preview')).not.toBeNull();
  });
});
