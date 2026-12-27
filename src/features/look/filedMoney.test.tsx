import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { clearMocks } from '@tauri-apps/api/mocks';
import { afterEach, describe, expect, it } from 'vitest';
import App from '../../App';
import { installFakeCore } from '../../dev/fakeCore';
import { fake } from '../../dev/papers';
import { listShelf, type AmountReading, type Shelf } from '../../lib/ipc';

afterEach(() => {
  cleanup();
  clearMocks();
});

const press = (key: string, extra: Partial<KeyboardEventInit> = {}) =>
  act(async () => {
    fireEvent.keyDown(document.activeElement ?? window, { key, ...extra });
  });

async function openFiled(paper: ReturnType<typeof fake>, shelf: Shelf) {
  const core = installFakeCore({ inbox: [paper] });
  render(<App />);
  await screen.findByRole('button', { name: /File it/ });
  await press('Enter');
  await waitFor(() => expect(core.filed).toHaveLength(1));
  fireEvent.click(await screen.findByRole('button', { name: new RegExp(`^Open ${shelf}`) }));
  return core;
}

const read = (money: Partial<AmountReading> = {}): AmountReading => ({
  totalMinor: '125000', currency: 'PHP', moneyDirection: 'out', amountNeedsCheck: false, currencyIsGuess: false, ...money,
});

const textbox = (name: RegExp) => screen.getByRole('textbox', { name });

describe('the amount on a filed paper', () => {
  it('shows the amount in the filed sentence and changes it with the desk’s words and Undo', async () => {
    const paper = fake(1, 'receipt', { date: '2026-04-17', store: 'Corner Shop' });
    paper.suggestion.money = read();
    const core = await openFiled(paper, 'Receipts');
    const filed = () => document.querySelector('.filed .sentence')!.textContent!;

    await waitFor(() => expect(filed()).toContain('for ₱1,250.00.'));
    expect(filed()).toContain('is in Receipts, dated 17 Apr 2026');
    expect(screen.getByRole('button', { name: 'PHP, money out. Change' })).toBeInTheDocument();
    expect(screen.queryByText(/which currency/i)).toBeNull();
    expect(core.called('money_get')).toEqual([{ id: 1 }]);

    fireEvent.click(screen.getByRole('button', { name: 'PHP, money out. Change' }));
    fireEvent.click(await screen.findByRole('button', { name: /^JPY/ }));
    await screen.findByText('Currency saved.');
    expect(core.called('money_set')).toEqual([{ id: 1, currency: 'JPY' }]);
    await waitFor(() => expect(filed()).toContain('for ¥1,250.'));

    await press('z', { metaKey: true });
    await screen.findByText('Put back.');
    expect(core.called('money_undo')).toEqual([{ id: 1 }]);
    await waitFor(() => expect(filed()).toContain('for ₱1,250.00.'));

    const amount = textbox(/^Amount/);
    await act(async () => amount.focus());
    amount.textContent = '1,300.50';
    await press('Enter');
    await screen.findByText('Amount saved.');
    expect(core.called('money_set').at(-1)).toEqual({ id: 1, totalMinor: '130050' });
    await waitFor(() => expect(filed()).toContain('for ₱1,300.50.'));

    fireEvent.click(screen.getByRole('button', { name: 'PHP, money out. Change' }));
    fireEvent.click(await screen.findByRole('button', { name: 'Money in' }));
    await screen.findByText('Direction saved.');
    expect(core.called('money_set').at(-1)).toEqual({ id: 1, moneyDirection: 'in' });
    await waitFor(() => expect(filed()).toContain('It is money in: ₱1,300.50.'));

    fireEvent.keyDown(window, { key: 'z', metaKey: true });
    await waitFor(() => expect(core.called('money_undo')).toHaveLength(2));
    await waitFor(() => expect(filed()).toContain('for ₱1,300.50.'));
    expect(filed()).not.toContain('money in');
  });

  it('shows one quiet Add the amount link only for receipts, bills and warranties with no amount', async () => {
    for (const [shelf, shows] of [
      ['Receipts', true], ['Bills', true], ['Warranties', true],
      ['IDs', false], ['Medical', false], ['Important', false],
    ] as [Shelf, boolean][]) {
      const core = installFakeCore({ shelves: [[1, null], [1, null], [1, null], [1, null], [1, null], [1, null]] });
      render(<App />);
      fireEvent.click(await screen.findByRole('button', { name: new RegExp(`^Open ${shelf}`) }));
      await screen.findByRole('textbox', { name: 'Name' });
      await waitFor(() => expect(core.called('money_get')).toHaveLength(1));
      await act(async () => { await new Promise((resolve) => setTimeout(resolve, 0)); });
      const links = screen.queryAllByRole('button', { name: 'Add the amount' });
      expect(links).toHaveLength(shows ? 1 : 0);
      if (shows) expect(links[0]!.className).toBe('filed-link');
      else expect(document.querySelector('.filed .cur-line')).toBeNull();
      expect(document.querySelector('.filed .note')).toBeNull();
      cleanup();
      clearMocks();
    }
  });

  it('opens an empty amount word from Add the amount and asks for the currency once an amount is saved', async () => {
    const paper = fake(1, 'receipt', { date: '2026-04-17', store: 'Corner Shop' });
    const core = await openFiled(paper, 'Receipts');
    fireEvent.click(await screen.findByRole('button', { name: 'Add the amount' }));
    const amount = await screen.findByRole('textbox', { name: /^Amount/ });
    await waitFor(() => expect(amount).toHaveFocus());
    expect(amount.textContent).toBe('');
    await act(async () => amount.focus());
    amount.textContent = '12.50';
    await press('Enter');
    await screen.findByText('Amount saved.');
    expect(core.called('money_set')).toEqual([{ id: 1, totalMinor: '1250' }]);
    expect(document.querySelector('.filed .sentence')!.textContent).toContain('for 12.50 which currency?.');
    expect(screen.getByRole('button', { name: 'Which currency? Choose' })).toBeInTheDocument();
    expect(screen.getByText('This paper doesn’t say which currency. Choose one if you know it.')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Add the amount' })).toBeNull();
    expect(screen.getByRole('button', { name: 'Money out. Change' })).toBeInTheDocument();
  });

  it('keeps a guessed currency unwritten and reads the amount in hundredths until chosen', async () => {
    const paper = fake(1, 'receipt', { date: '2026-04-17', store: 'Gulf Shop' });
    paper.suggestion.money = read({ totalMinor: '12345', currency: 'KWD', currencyIsGuess: true, amountNeedsCheck: true });
    const core = await openFiled(paper, 'Receipts');
    const filed = () => document.querySelector('.filed .sentence')!.textContent!;
    await waitFor(() => expect(filed()).toContain('for 12.34 which currency?.'));
    expect(screen.getByText('This paper doesn’t say which currency. Choose one if you know it.')).toBeInTheDocument();
    expect(screen.queryByText('KWD · Money out')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'Which currency? Choose' }));
    fireEvent.click(await screen.findByRole('button', { name: /^KWD/ }));
    await waitFor(() => expect(filed()).toContain('for KWD 12.340.'));
    expect(screen.getByText('Check the underlined amount. It was hard to read.')).toBeInTheDocument();
    expect(core.called('money_set')).toEqual([{ id: 1, currency: 'KWD' }]);
  });

  it('shows the currency question, check note and direction the desk uses', async () => {
    const paper = fake(1, 'receipt', { date: '2026-04-17', store: 'Corner Shop' });
    paper.suggestion.money = read({ currency: null, totalMinor: '125000' });
    const core = await openFiled(paper, 'Receipts');
    await waitFor(() => expect(document.querySelector('.filed .sentence')!.textContent).toContain('for 1,250.00 which currency?.'));
    expect(screen.getByRole('button', { name: 'Which currency? Choose' })).toBeInTheDocument();
    expect(screen.getByText('This paper doesn’t say which currency. Choose one if you know it.')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Which currency? Choose' }));
    fireEvent.click(await screen.findByRole('button', { name: /^PHP/ }));
    await screen.findByText('Currency saved.');
    expect(core.called('money_set')).toEqual([{ id: 1, currency: 'PHP' }]);
    await waitFor(() => expect(document.querySelector('.filed .sentence')!.textContent).toContain('for ₱1,250.00.'));
    expect(screen.queryByRole('button', { name: 'Which currency? Choose' })).toBeNull();
    expect(screen.queryByText('This paper doesn’t say which currency. Choose one if you know it.')).toBeNull();
    cleanup();
    clearMocks();

    const doubtful = fake(2, 'receipt', { date: '2026-04-17', store: 'Corner Shop' });
    doubtful.suggestion.money = read({ amountNeedsCheck: true });
    await openFiled(doubtful, 'Receipts');
    await waitFor(() => expect(document.querySelector('.filed .sentence')!.textContent).toContain('for ₱1,250.00.'));
    expect(screen.getByText('Check the underlined amount. It was hard to read.')).toBeInTheDocument();
    expect(screen.getByRole('textbox', { name: /^Amount.*please check/ })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'PHP, money out. Change' })).toBeInTheDocument();
  });

  it('starts the currency question on the first currency or the guess, and the known currency', async () => {
    let paper = fake(1, 'receipt', { date: '2026-04-17', store: 'Corner Shop' });
    paper.suggestion.money = read({ currency: null, totalMinor: '125000' });
    await openFiled(paper, 'Receipts');
    await waitFor(() => expect(document.querySelector('.filed .sentence')!.textContent).toContain('for 1,250.00 which currency?.'));
    fireEvent.click(screen.getByRole('button', { name: 'Which currency? Choose' }));
    expect(screen.getByRole('dialog').querySelector('button[data-code="PHP"]')).toHaveFocus();
    cleanup();
    clearMocks();

    paper = fake(2, 'receipt', { date: '2026-04-17', store: 'Gulf Shop' });
    paper.suggestion.money = read({ currency: 'USD', currencyIsGuess: true, totalMinor: '125000' });
    await openFiled(paper, 'Receipts');
    await waitFor(() => expect(document.querySelector('.filed .sentence')!.textContent).toContain('for 1,250.00 which currency?.'));
    fireEvent.click(screen.getByRole('button', { name: 'Which currency? Choose' }));
    expect(screen.getByRole('dialog').querySelector('button[data-code="USD"]')).toHaveFocus();
    cleanup();
    clearMocks();

    paper = fake(3, 'receipt', { date: '2026-04-17', store: 'Tokyo Shop' });
    paper.suggestion.money = read({ currency: 'JPY', totalMinor: '1250' });
    await openFiled(paper, 'Receipts');
    fireEvent.click(await screen.findByRole('button', { name: 'JPY, money out. Change' }));
    expect(screen.getByRole('dialog').querySelector('button[data-code="JPY"]')).toHaveFocus();
  });

  it('keeps the keyboard on the control after a currency or direction choice', async () => {
    const paper = fake(1, 'receipt', { date: '2026-04-17', store: 'Corner Shop' });
    paper.suggestion.money = read({ currency: null, totalMinor: '125000' });
    await openFiled(paper, 'Receipts');
    await waitFor(() => expect(document.querySelector('.filed .sentence')!.textContent).toContain('for 1,250.00 which currency?.'));
    fireEvent.click(screen.getByRole('button', { name: 'Which currency? Choose' }));
    fireEvent.click(await screen.findByRole('button', { name: /^PHP/ }));
    await screen.findByText('Currency saved.');
    await waitFor(() => expect(screen.getByRole('button', { name: 'PHP, money out. Change' })).toHaveFocus());
    fireEvent.click(screen.getByRole('button', { name: 'PHP, money out. Change' }));
    fireEvent.click(await screen.findByRole('button', { name: 'Money in' }));
    await screen.findByText('Direction saved.');
    await waitFor(() => expect(screen.getByRole('button', { name: 'PHP, money in. Change' })).toHaveFocus());
  });

  it('returns the keyboard to the control that came back after Undo', async () => {
    const paper = fake(1, 'receipt', { date: '2026-04-17', store: 'Corner Shop' });
    paper.suggestion.money = read({ currency: null, totalMinor: '125000' });
    await openFiled(paper, 'Receipts');
    await waitFor(() => expect(document.querySelector('.filed .sentence')!.textContent).toContain('for 1,250.00 which currency?.'));
    fireEvent.click(screen.getByRole('button', { name: 'Which currency? Choose' }));
    fireEvent.click(await screen.findByRole('button', { name: /^PHP/ }));
    await screen.findByText('Currency saved.');
    await waitFor(() => expect(screen.getByRole('button', { name: 'PHP, money out. Change' })).toBeInTheDocument());
    fireEvent.keyDown(window, { key: 'z', metaKey: true });
    await screen.findByText('Put back.');
    await waitFor(() => expect(screen.getByRole('button', { name: 'Which currency? Choose' })).toHaveFocus());

    fireEvent.click(screen.getByRole('button', { name: 'Which currency? Choose' }));
    fireEvent.click(await screen.findByRole('button', { name: /^PHP/ }));
    await screen.findByText('Currency saved.');
    await waitFor(() => expect(screen.getByRole('button', { name: 'PHP, money out. Change' })).toBeInTheDocument());
    fireEvent.click(screen.getByRole('button', { name: 'PHP, money out. Change' }));
    fireEvent.click(await screen.findByRole('button', { name: 'Money in' }));
    await screen.findByText('Direction saved.');
    await waitFor(() => expect(screen.getByRole('button', { name: 'PHP, money in. Change' })).toBeInTheDocument());
    fireEvent.keyDown(window, { key: 'z', metaKey: true });
    await waitFor(() => expect(screen.getByRole('button', { name: 'PHP, money out. Change' })).toHaveFocus());
  });

  it('puts the keyboard back on Add the amount after Escape', async () => {
    const paper = fake(1, 'receipt', { date: '2026-04-17', store: 'Corner Shop' });
    await openFiled(paper, 'Receipts');
    const add = await screen.findByRole('button', { name: 'Add the amount' });
    add.focus();
    fireEvent.click(add);
    const amount = await screen.findByRole('textbox', { name: /^Amount/ });
    await waitFor(() => expect(amount).toHaveFocus());
    fireEvent.keyDown(amount, { key: 'Escape' });
    await waitFor(() => expect(screen.getByRole('button', { name: 'Add the amount' })).toHaveFocus());
  });
})

it('reads the saved amount again when the filed paper finishes being read', async () => {
  const paper = fake(1, 'receipt', { date: '2026-04-17', store: 'Corner Shop' });
  paper.suggestion.money = read();
  const core = installFakeCore({ inbox: [paper] });
  render(<App />);
  await screen.findByRole('button', { name: /File it/ });
  await press('Enter');
  await waitFor(() => expect(core.filed).toHaveLength(1));
  core.fail('money_get', 'moneyFailed', 'This paper’s saved amount is damaged.');
  fireEvent.click(await screen.findByRole('button', { name: /^Open Receipts/ }));
  await screen.findByText('This paper’s saved amount is damaged.');
  expect(core.called('money_get')).toHaveLength(1);
  core.fail('money_get', null);
  const [filed] = await listShelf('Receipts');
  await act(async () => {
    await core.progress({ files: [{ relPath: filed!.path, state: 'done', detail: '' }], total: 1, completed: 1 });
  });
  await waitFor(() => expect(core.called('money_get')).toHaveLength(2));
  await waitFor(() => expect(document.querySelector('.filed .sentence')!.textContent).toContain('for ₱1,250.00.'));
  expect(screen.queryByText('This paper’s saved amount is damaged.')).toBeNull();
});

it('announces when a typed amount on a filed paper cannot be read', async () => {
  const paper = fake(1, 'receipt', { date: '2026-04-17', store: 'Corner Shop' });
  paper.suggestion.money = read();
  await openFiled(paper, 'Receipts');
  await waitFor(() => expect(document.querySelector('.filed .sentence')!.textContent).toContain('for ₱1,250.00.'));
  const amount = textbox(/^Amount/);
  await act(async () => amount.focus());
  amount.textContent = 'about ten';
  await press('Enter');
  const words = await screen.findByText(/can’t read that amount/);
  expect(words.closest('[role="alert"]')).not.toBeNull();
});

it('takes the reminder back with Cmd+Z when it was the last change, not the amount before it', async () => {
  const paper = fake(1, 'receipt', { date: '2026-04-17', store: 'Corner Shop' });
  paper.suggestion.money = read();
  const core = await openFiled(paper, 'Receipts');
  await screen.findByRole('textbox', { name: /^Amount/ });
  await act(async () => textbox(/^Amount/).focus());
  textbox(/^Amount/).textContent = '1,300.50';
  await press('Enter');
  await screen.findByText('Amount saved.');
  fireEvent.click(screen.getByRole('button', { name: 'Add a reminder' }));
  const when = await waitFor(() => {
    const word = document.querySelector<HTMLElement>('.reminder [role="textbox"]');
    expect(word).not.toBeNull();
    return word!;
  });
  await act(async () => when.focus());
  when.textContent = '3 Jan 2027';
  await press('Enter');
  await screen.findByText('Reminder set for 3 Jan 2027.');
  await press('z', { metaKey: true });
  await waitFor(() => expect(core.called('remove_reminder')).toHaveLength(1));
  expect(core.called('money_undo')).toHaveLength(0);
});

it('shows the same guessed yen on the desk and in the drawer, and 1,500 once JPY is chosen', async () => {
  const paper = fake(1, 'receipt', { date: '2026-04-17', store: 'Corner Shop' });
  // A reading is in the guessed currency's own units; what the window is shown is in hundredths.
  paper.suggestion.money = read({ totalMinor: '1500', currency: 'JPY', currencyIsGuess: true });
  installFakeCore({ inbox: [paper] });
  render(<App />);
  await screen.findByRole('button', { name: /File it/ });
  const desk = () => document.querySelector('.say .sentence')!.textContent!;
  await waitFor(() => expect(desk()).toContain('1,500.00 which currency?'));
  fireEvent.click(screen.getByRole('button', { name: 'Which currency? Choose' }));
  fireEvent.click(await screen.findByRole('button', { name: /^JPY/ }));
  await waitFor(() => expect(desk()).toContain('¥1,500.'));
  cleanup();
  clearMocks();

  const core = await openFiled(paper, 'Receipts');
  const filed = () => document.querySelector('.filed .sentence')!.textContent!;
  await waitFor(() => expect(filed()).toContain('for 1,500.00 which currency?.'));
  fireEvent.click(screen.getByRole('button', { name: 'Which currency? Choose' }));
  fireEvent.click(await screen.findByRole('button', { name: /^JPY/ }));
  await waitFor(() => expect(filed()).toContain('for ¥1,500.'));
  expect(core.called('money_set')).toEqual([{ id: 1, currency: 'JPY' }]);
});

it('keeps a guessed yen total whole when the currency is chosen on the desk and then filed', async () => {
  const paper = fake(1, 'receipt', { date: '2026-04-17', store: 'Corner Shop' });
  paper.suggestion.money = read({ totalMinor: '1500', currency: 'JPY', currencyIsGuess: true });
  const core = installFakeCore({ inbox: [paper] });
  render(<App />);
  fireEvent.click(await screen.findByRole('button', { name: 'Which currency? Choose' }));
  fireEvent.click(await screen.findByRole('button', { name: /^JPY/ }));
  fireEvent.click(screen.getByRole('button', { name: /File it/ }));
  await waitFor(() => expect(core.filed).toHaveLength(1));
  fireEvent.click(await screen.findByRole('button', { name: /^Open Receipts/ }));
  await waitFor(() => expect(document.querySelector('.filed .sentence')!.textContent).toContain('for ¥1,500.'));
});

it('never shows 12.50 as 1,250 once it is called yen', async () => {
  const paper = fake(1, 'receipt', { date: '2026-04-17', store: 'Corner Shop' });
  paper.suggestion.money = read({ totalMinor: '1250', currency: null });
  await openFiled(paper, 'Receipts');
  const filed = () => document.querySelector('.filed .sentence')!.textContent!;
  await waitFor(() => expect(filed()).toContain('for 12.50 which currency?.'));
  fireEvent.click(screen.getByRole('button', { name: 'Which currency? Choose' }));
  fireEvent.click(await screen.findByRole('button', { name: /^JPY/ }));
  await waitFor(() => expect(filed()).toContain('for ¥12.'));
  expect(filed()).not.toContain('1,250');
  expect(screen.getByText('Check the underlined amount. It was hard to read.')).toBeInTheDocument();
});
