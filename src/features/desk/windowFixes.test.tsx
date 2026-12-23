import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { clearMocks } from '@tauri-apps/api/mocks';
import { afterEach, describe, expect, it } from 'vitest';
import App from '../../App';
import { installFakeCore } from '../../dev/fakeCore';
import { fake } from '../../dev/papers';

afterEach(() => {
  cleanup();
  clearMocks();
});

const press = (key: string) =>
  act(async () => {
    fireEvent.keyDown(document.activeElement ?? window, { key });
  });

describe('a name typed by hand while the paper is still being read', () => {
  async function byHand() {
    const paper = fake(1, 'reading');
    paper.suggestion.docKind = 'unknown';
    const core = installFakeCore({ inbox: [paper] });
    render(<App />);
    await act(async () => fireEvent.click(await screen.findByRole('button', { name: 'Fill it in by hand' })));
    const word = await screen.findByRole('textbox', { name: 'Name' });
    await act(async () => word.focus());
    const finish = async () => {
      Object.assign(paper.suggestion, { docKind: 'receipt', shelf: 'Receipts', store: 'Panday Supply', item: 'Nails', date: '2026-10-14' });
      await act(async () => core.finishReading(1));
      await waitFor(() => expect(core.called('suggest_file').length).toBeGreaterThan(1));
    };
    return { core, word, finish };
  }

  const type = (word: HTMLElement, text: string) =>
    act(async () => {
      word.textContent = text;
      fireEvent.input(word);
    });

  it('keeps the word and its focus, and files under that name', async () => {
    const { core, word, finish } = await byHand();
    await type(word, 'Shed nails');
    await finish();
    expect(word).toHaveFocus();
    expect(word).toHaveTextContent('Shed nails');
    await press('Enter');
    expect(core.called('file_file')).toHaveLength(0);
    expect(screen.getByRole('textbox', { name: 'Name' })).toHaveTextContent('Shed nails');
    await act(async () => fireEvent.click(screen.getByRole('button', { name: /File it|Choose/ })));
    if (!core.called('file_file').length) await press('1');
    if (!core.called('file_file').length) await act(async () => fireEvent.click(screen.getByRole('button', { name: /File it/ })));
    await waitFor(() => expect(core.called('file_file')).toHaveLength(1));
    expect(JSON.stringify(core.called('file_file')[0])).toMatch(/shed-nails/i);
  });

  it('does not take away an empty word that has focus', async () => {
    const { word, finish } = await byHand();
    await finish();
    expect(word).toHaveFocus();
    // Once it is left empty, the sentence says what was read.
    await act(async () => word.blur());
    await waitFor(() => expect(screen.queryByRole('textbox', { name: 'Name' })).toBeNull());
  });
});
