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
    await screen.findByText('Money in saved. New papers from Corner Shop will start this way.');
    expect(core.called('money_set').at(-1)).toEqual({ id: 1, moneyDirection: 'in' });
    await waitFor(() => expect(filed()).toContain('It is money in: ₱1,300.50.'));

    fireEvent.keyDown(window, { key: 'z', metaKey: true });
    await waitFor(() => expect(core.called('money_undo')).toHaveLength(2));
    await waitFor(() => expect(filed()).toContain('for ₱1,300.50.'));
    expect(filed()).not.toContain('money in');
  });

  it('says Money out is saved only when an in was remembered before', async () => {
    const paper = fake(1, 'receipt', { date: '2026-04-17', store: 'Corner Shop' });
    paper.suggestion.money = read();
    await openFiled(paper, 'Receipts');
    fireEvent.click(await screen.findByRole('button', { name: 'PHP, money out. Change' }));
    fireEvent.click(await screen.findByRole('button', { name: 'Money in' }));
    await screen.findByText('Money in saved. New papers from Corner Shop will start this way.');
    fireEvent.click(screen.getByRole('button', { name: 'PHP, money in. Change' }));
    fireEvent.click(await screen.findByRole('button', { name: 'Money out' }));
    await screen.findByText('Money out saved. New papers from Corner Shop will start this way.');
  });

  it('keeps today’s Direction saved words for a refund paper and for no name', async () => {
    const refund = fake(1, 'receipt', { date: '2026-04-17', store: 'Cedar Market', item: 'refund receipt' });
    refund.suggestion.money = read();
    await openFiled(refund, 'Receipts');
    fireEvent.click(await screen.findByRole('button', { name: 'PHP, money out. Change' }));
    fireEvent.click(await screen.findByRole('button', { name: 'Money in' }));
    await screen.findByText('Direction saved.');
    expect(screen.queryByText(/Money in saved/)).toBeNull();
    cleanup();
    clearMocks();

    const unnamed = fake(1, 'receipt', { date: '2026-04-17', store: 'Store' });
    unnamed.suggestion.money = read();
    await openFiled(unnamed, 'Receipts');
    fireEvent.click(await screen.findByRole('button', { name: 'PHP, money out. Change' }));
    fireEvent.click(await screen.findByRole('button', { name: 'Money in' }));
    await screen.findByText('Direction saved.');
    expect(screen.queryByText(/Money in saved/)).toBeNull();
  });

  it('shows the remembered name as plain text with Undo even when it is long', async () => {
    const name = '<b>Pine</b> & Sons Garden Supply with a long invented shop name';
    const paper = fake(1, 'receipt', { date: '2026-04-17', store: name });
    paper.suggestion.money = read();
    await openFiled(paper, 'Receipts');
    fireEvent.click(await screen.findByRole('button', { name: 'PHP, money out. Change' }));
    fireEvent.click(await screen.findByRole('button', { name: 'Money in' }));
    await screen.findByText(`Money in saved. New papers from ${name} will start this way.`);
    const line = document.querySelector('.money-said')!;
    expect(line.querySelector('b')).toBeNull();
    expect(line.querySelector('button')).not.toBeNull();
    expect(line.textContent).toContain('Undo');
  });

  it('remembers Money in from the desk so a waiting paper from the same name starts as in', async () => {
    const first = fake(1, 'receipt', { date: '2026-04-17', store: 'Corner Shop' });
    first.suggestion.money = read();
    const second = fake(2, 'receipt', { date: '2026-04-18', store: 'CORNER SHOP CORP.' });
    second.suggestion.money = read({ totalMinor: '60000' });
    const core = installFakeCore({ inbox: [first, second] });
    render(<App />);
    await screen.findByRole('button', { name: /File it/ });
    const sentence = () => document.querySelector('.sentence')!.textContent!;
    expect(sentence()).toContain('for ₱1,250.00.');
    fireEvent.click(screen.getByRole('button', { name: 'PHP, money out. Change' }));
    fireEvent.click(await screen.findByRole('button', { name: 'Money in' }));
    expect(sentence()).toContain('It is money in: ₱1,250.00.');
    fireEvent.click(screen.getByRole('button', { name: /File it/ }));
    await waitFor(() => expect(core.filed).toHaveLength(1));
    expect(core.filed[0]!.edits.moneyDirection).toBe('in');
    await waitFor(() => expect(sentence()).toContain('It is money in: ₱600.00.'));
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
    await screen.findByText('Money in saved. New papers from Corner Shop will start this way.');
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
    await screen.findByText('Money in saved. New papers from Corner Shop will start this way.');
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

const filedSentence = () => document.querySelector('.filed .sentence')!.textContent!;
const rawUndo = () => window.dispatchEvent(
  new KeyboardEvent('keydown', { key: 'z', metaKey: true, cancelable: true, bubbles: true }),
);
const drainMicrotasks = async () => {
  for (let i = 0; i < 20; i += 1) await Promise.resolve();
};

async function typeAmount(value: string) {
  const amount = await screen.findByRole('textbox', { name: /^Amount/ });
  await act(async () => amount.focus());
  amount.textContent = value;
  await press('Enter');
}

describe('money changes and Undo races', () => {
  it('takes the saved amount back with Cmd+Z even before the saved line is drawn', async () => {
    const paper = fake(1, 'receipt', { date: '2026-04-17', store: 'Corner Shop' });
    paper.suggestion.money = read();
    const core = await openFiled(paper, 'Receipts');
    await waitFor(() => expect(filedSentence()).toContain('for ₱1,250.00.'));
    const release = core.hold('money_set');
    await typeAmount('1,300.50');
    expect(core.called('money_set')).toEqual([{ id: 1, totalMinor: '130050' }]);
    expect(document.querySelector('.money-said')).toBeNull();
    release();
    await drainMicrotasks();
    // The save has answered but React has not drawn the saved line yet.
    expect(document.querySelector('.money-said')).toBeNull();
    rawUndo();
    await waitFor(() => expect(core.called('money_undo')).toEqual([{ id: 1 }]));
    await waitFor(() => expect(filedSentence()).toContain('for ₱1,250.00.'));
    expect(core.called('undo_filing')).toEqual([]);
  });

  it('waits for a saving amount and then undoes it with Cmd+Z', async () => {
    const paper = fake(1, 'receipt', { date: '2026-04-17', store: 'Corner Shop' });
    paper.suggestion.money = read();
    const core = await openFiled(paper, 'Receipts');
    await waitFor(() => expect(filedSentence()).toContain('for ₱1,250.00.'));
    const release = core.hold('money_set');
    await typeAmount('1,300.50');
    await press('z', { metaKey: true });
    expect(core.called('money_undo')).toEqual([]);
    expect(core.called('undo_filing')).toEqual([]);
    await act(async () => release());
    await waitFor(() => expect(core.called('money_undo')).toEqual([{ id: 1 }]));
    await screen.findByText('Put back.');
    await waitFor(() => expect(filedSentence()).toContain('for ₱1,250.00.'));
    expect(core.called('undo_filing')).toEqual([]);
  });

  it('does nothing when the save answered by a waiting Undo failed, and shows its message', async () => {
    const paper = fake(1, 'receipt', { date: '2026-04-17', store: 'Corner Shop' });
    paper.suggestion.money = read();
    const core = await openFiled(paper, 'Receipts');
    await waitFor(() => expect(filedSentence()).toContain('for ₱1,250.00.'));
    const release = core.hold('money_set');
    core.fail('money_set', 'moneyFailed', 'That amount couldn’t be saved. Try again.');
    await typeAmount('1,300.50');
    await press('z', { metaKey: true });
    await act(async () => release());
    await screen.findByText('That amount couldn’t be saved. Try again.');
    await act(async () => new Promise((done) => setTimeout(done, 0)));
    expect(core.called('money_undo')).toEqual([]);
    expect(core.called('undo_filing')).toEqual([]);
    expect(screen.queryByText('Put back.')).toBeNull();
  });

  it('two fast Undo presses after an amount change take back only that amount, never an older paper change', async () => {
    const paperA = fake(1, 'receipt', { date: '2026-04-17', store: 'Corner Shop' });
    paperA.suggestion.money = read();
    const paperB = fake(2, 'receipt', { date: '2026-04-18', store: 'Other Shop' });
    const core = installFakeCore({ inbox: [paperA, paperB] });
    render(<App />);
    await screen.findByRole('button', { name: /File it/ });
    await press('Enter');
    await press('Enter');
    await waitFor(() => expect(core.filed).toHaveLength(2));
    fireEvent.click(await screen.findByRole('button', { name: /^Open Receipts/ }));
    const rows = await screen.findAllByRole('option');
    const rowB = rows.find((row) => row.textContent?.includes('Other Shop'))!;
    fireEvent.click(rowB);
    await screen.findByRole('textbox', { name: 'Name' });
    // An older change on another paper.
    fireEvent.click(screen.getByRole('button', { name: 'Drawer: Receipts. Move' }));
    await press('3');
    await waitFor(() => expect(document.querySelector('.slip.on')).toHaveTextContent('Moved to Bills.'));
    const rowA = (await screen.findAllByRole('option')).find((row) => row.textContent?.includes('Corner Shop'))!;
    fireEvent.click(rowA);
    await waitFor(() => expect(filedSentence()).toContain('for ₱1,250.00.'));
    await typeAmount('1,300.50');
    await screen.findByText('Amount saved.');
    await waitFor(() => expect(filedSentence()).toContain('for ₱1,300.50.'));
    const release = core.hold('money_undo');
    await press('z', { metaKey: true });
    await press('z', { metaKey: true });
    await waitFor(() => expect(core.called('money_undo')).toEqual([{ id: 1 }]));
    expect(core.called('undo_filing')).toEqual([]);
    await act(async () => release());
    await screen.findByText('Put back.');
    await waitFor(() => expect(filedSentence()).toContain('for ₱1,250.00.'));
    expect(core.called('money_undo')).toEqual([{ id: 1 }]);
    expect(core.called('undo_filing')).toEqual([]);
  });

  it('keeps a typed amount while a save waits its turn, and shows saved text after leaving the box', async () => {
    const paper = fake(1, 'receipt', { date: '2026-04-17', store: 'Corner Shop' });
    paper.suggestion.money = read();
    const core = await openFiled(paper, 'Receipts');
    await waitFor(() => expect(filedSentence()).toContain('for ₱1,250.00.'));
    await typeAmount('1,300.50');
    await screen.findByText('Amount saved.');
    await waitFor(() => expect(filedSentence()).toContain('for ₱1,300.50.'));
    const release = core.hold('money_undo');
    await press('z', { metaKey: true });
    await waitFor(() => expect(core.called('money_undo')).toEqual([{ id: 1 }]));
    const amount = textbox(/^Amount/);
    await act(async () => amount.focus());
    amount.textContent = '2,000.00';
    fireEvent.input(amount);
    await press('Enter');
    // The save waits behind the Undo still in flight; what was typed stays.
    expect(textbox(/^Amount/).textContent).toBe('2,000.00');
    expect(core.called('money_set')).toHaveLength(1);
    await act(async () => release());
    await waitFor(() => expect(filedSentence()).toContain('for ₱2,000.00.'));
    expect(textbox(/^Amount/).textContent).toBe('₱2,000.00');
    expect(core.called('money_set').at(-1)).toEqual({ id: 1, totalMinor: '200000' });
  });

  it('keeps typed text while an Undo answers late and does not take focus the person moved', async () => {
    const paper = fake(1, 'receipt', { date: '2026-04-17', store: 'Corner Shop' });
    paper.suggestion.money = read();
    const core = await openFiled(paper, 'Receipts');
    await waitFor(() => expect(filedSentence()).toContain('for ₱1,250.00.'));
    await typeAmount('1,300.50');
    await screen.findByText('Amount saved.');
    await waitFor(() => expect(filedSentence()).toContain('for ₱1,300.50.'));
    const release = core.hold('money_undo');
    await press('z', { metaKey: true });
    await waitFor(() => expect(core.called('money_undo')).toEqual([{ id: 1 }]));
    const amount = textbox(/^Amount/);
    await act(async () => amount.focus());
    amount.textContent = '2,000.00';
    fireEvent.input(amount);
    await act(async () => release());
    await screen.findByText('Put back.');
    expect(textbox(/^Amount/).textContent).toBe('2,000.00');
    expect(textbox(/^Amount/)).toHaveFocus();
  });

  it('does not move focus back to a money control after the person moved focus during a currency save', async () => {
    const paper = fake(1, 'receipt', { date: '2026-04-17', store: 'Corner Shop' });
    paper.suggestion.money = read();
    const core = await openFiled(paper, 'Receipts');
    await waitFor(() => expect(filedSentence()).toContain('for ₱1,250.00.'));
    const release = core.hold('money_set');
    fireEvent.click(screen.getByRole('button', { name: 'PHP, money out. Change' }));
    fireEvent.click(await screen.findByRole('button', { name: /^JPY/ }));
    await waitFor(() => expect(core.called('money_set')).toEqual([{ id: 1, currency: 'JPY' }]));
    const name = textbox(/^Name/);
    await act(async () => name.focus());
    await act(async () => release());
    await screen.findByText('Currency saved.');
    await waitFor(() => expect(filedSentence()).toContain('for ¥1,250.'));
    expect(name).toHaveFocus();
  });

  it('does not let a closed currency menu take focus back after the person moved to the amount', async () => {
    const paper = fake(1, 'receipt', { date: '2026-04-17', store: 'Corner Shop' });
    paper.suggestion.money = read();
    const core = await openFiled(paper, 'Receipts');
    await waitFor(() => expect(filedSentence()).toContain('for ₱1,250.00.'));
    const release = core.hold('money_set');
    fireEvent.click(screen.getByRole('button', { name: 'PHP, money out. Change' }));
    fireEvent.click(await screen.findByRole('button', { name: /^JPY/ }));
    const amount = textbox(/^Amount/);
    await act(async () => amount.focus());
    await act(async () => release());
    await screen.findByText('Currency saved.');
    expect(core.called('money_set')).toEqual([{ id: 1, currency: 'JPY' }]);
    await act(async () => new Promise((done) => setTimeout(done, 0)));
    expect(amount).toHaveFocus();
  });

  it('still takes back the amount saved on another paper when the drawer shows a different paper', async () => {
    const paperA = fake(1, 'receipt', { date: '2026-04-17', store: 'Corner Shop' });
    paperA.suggestion.money = read();
    const paperB = fake(2, 'receipt', { date: '2026-04-18', store: 'Other Shop' });
    const core = installFakeCore({ inbox: [paperA, paperB] });
    render(<App />);
    await screen.findByRole('button', { name: /File it/ });
    await press('Enter');
    await press('Enter');
    await waitFor(() => expect(core.filed).toHaveLength(2));
    fireEvent.click(await screen.findByRole('button', { name: /^Open Receipts/ }));
    const rowA = (await screen.findAllByRole('option')).find((row) => row.textContent?.includes('Corner Shop'))!;
    fireEvent.click(rowA);
    await waitFor(() => expect(filedSentence()).toContain('for ₱1,250.00.'));
    await typeAmount('1,300.50');
    await screen.findByText('Amount saved.');
    const rows = await screen.findAllByRole('option');
    const rowB = rows.find((row) => row.textContent?.includes('Other Shop'))!;
    fireEvent.click(rowB);
    await waitFor(() => expect(document.querySelector('.filed-path')!.textContent).toContain('Other'));
    await press('z', { metaKey: true });
    await waitFor(() => expect(core.called('money_undo')).toEqual([{ id: 1 }]));
    expect(core.called('undo_filing')).toEqual([]);
  });
});

describe('the money Undo beside the amount', () => {
  const moneyUndoButton = () => {
    const line = document.querySelector('.money-said');
    expect(line?.textContent).toContain('Undo');
    const button = line?.querySelector('button');
    expect(button).not.toBeNull();
    return button as HTMLButtonElement;
  };

  async function saveAmount(value: string, shown: string) {
    await typeAmount(value);
    await waitFor(() => expect(filedSentence()).toContain(`for ${shown}.`));
    expect(document.querySelector('.money-said')?.textContent).toContain('Amount saved.');
  }

  async function renameTo(core: Awaited<ReturnType<typeof openFiled>>, value: string) {
    const name = textbox(/^Name/);
    await act(async () => name.focus());
    name.textContent = value;
    await press('Enter');
    await waitFor(() => expect(core.called('rename_file')).toHaveLength(1));
    await waitFor(() => expect(document.querySelector('.slip.on')).toHaveTextContent('Renamed.'));
  }

  async function setReminder() {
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
  }

  it('takes back only the amount with its Undo button after a rename, and leaves the rename for Cmd+Z', async () => {
    const paper = fake(1, 'receipt', { date: '2026-04-17', store: 'Corner Shop' });
    paper.suggestion.money = read();
    const core = await openFiled(paper, 'Receipts');
    await waitFor(() => expect(filedSentence()).toContain('for ₱1,250.00.'));
    const originalName = textbox(/^Name/).textContent!;
    await saveAmount('1,300.50', '₱1,300.50');
    await renameTo(core, 'Coffee beans');

    fireEvent.click(moneyUndoButton());
    await waitFor(() => expect(core.called('money_undo')).toEqual([{ id: 1 }]));
    await screen.findByText('Put back.');
    await waitFor(() => expect(filedSentence()).toContain('for ₱1,250.00.'));
    expect(core.called('undo_filing')).toEqual([]);
    expect(textbox(/^Name/).textContent).toBe('Coffee beans');

    await press('z', { metaKey: true });
    await waitFor(() => expect(core.called('undo_filing')).toEqual([{ id: 1 }]));
    await waitFor(() => expect(textbox(/^Name/).textContent).toBe(originalName));
    expect(core.called('money_undo')).toEqual([{ id: 1 }]);
  });

  it('takes back only the amount with its Undo button after a reminder, and leaves the reminder for Cmd+Z', async () => {
    const paper = fake(1, 'receipt', { date: '2026-04-17', store: 'Corner Shop' });
    paper.suggestion.money = read();
    const core = await openFiled(paper, 'Receipts');
    await waitFor(() => expect(filedSentence()).toContain('for ₱1,250.00.'));
    await saveAmount('1,300.50', '₱1,300.50');
    await setReminder();

    fireEvent.click(moneyUndoButton());
    await waitFor(() => expect(core.called('money_undo')).toEqual([{ id: 1 }]));
    await screen.findByText('Put back.');
    await waitFor(() => expect(filedSentence()).toContain('for ₱1,250.00.'));
    expect(core.called('remove_reminder')).toEqual([]);
    expect(screen.getByText('Reminder set for 3 Jan 2027.')).toBeInTheDocument();

    await press('z', { metaKey: true });
    await waitFor(() => expect(core.called('remove_reminder')).toHaveLength(1));
    await waitFor(() => expect(screen.queryByText('Reminder set for 3 Jan 2027.')).toBeNull());
    expect(core.called('money_undo')).toEqual([{ id: 1 }]);
  });

  it('takes back only the amount with its Undo button after the paper was sent to another drawer', async () => {
    const paper = fake(1, 'receipt', { date: '2026-04-17', store: 'Corner Shop' });
    paper.suggestion.money = read();
    const core = await openFiled(paper, 'Receipts');
    await waitFor(() => expect(filedSentence()).toContain('for ₱1,250.00.'));
    await saveAmount('1,300.50', '₱1,300.50');
    const releaseList = core.hold('list_shelf');
    try {
      fireEvent.click(screen.getByRole('button', { name: 'Drawer: Receipts. Move' }));
      await press('3');
      await waitFor(() => expect(document.querySelector('.slip.on')).toHaveTextContent('Moved to Bills.'), { timeout: 2000 });
      expect(core.called('move_file')).toEqual([{ id: 1, shelf: 'Bills', date: null }]);

      fireEvent.click(moneyUndoButton());
      await waitFor(() => expect(core.called('money_undo')).toEqual([{ id: 1 }]));
      await screen.findByText('Put back.');
      await waitFor(() => expect(filedSentence()).toContain('for ₱1,250.00.'));
      expect(core.called('undo_filing')).toEqual([]);
    } finally {
      await act(async () => releaseList());
    }
  });

  it('takes back only the amount with its Undo button after the money offer was cleared', async () => {
    const paper = fake(1, 'receipt', { date: '2026-04-17', store: 'Corner Shop' });
    paper.suggestion.money = read();
    const core = await openFiled(paper, 'Receipts');
    await waitFor(() => expect(filedSentence()).toContain('for ₱1,250.00.'));
    await saveAmount('1,300.50', '₱1,300.50');
    await setReminder();
    await press('z', { metaKey: true });
    await waitFor(() => expect(core.called('remove_reminder')).toHaveLength(1));
    await waitFor(() => expect(document.querySelector('.money-said')?.textContent).toContain('Amount saved.'));
    expect(core.called('money_undo')).toEqual([]);

    fireEvent.click(moneyUndoButton());
    await waitFor(() => expect(core.called('money_undo')).toEqual([{ id: 1 }]));
    await waitFor(() => expect(filedSentence()).toContain('for ₱1,250.00.'));
    expect(core.called('undo_filing')).toEqual([]);
  });

  it('takes back the amount once when its Undo button is clicked twice quickly', async () => {
    const paper = fake(1, 'receipt', { date: '2026-04-17', store: 'Corner Shop' });
    paper.suggestion.money = read();
    const core = await openFiled(paper, 'Receipts');
    await waitFor(() => expect(filedSentence()).toContain('for ₱1,250.00.'));
    await saveAmount('1,300.50', '₱1,300.50');
    await renameTo(core, 'Coffee beans');
    const release = core.hold('money_undo');
    const button = moneyUndoButton();
    fireEvent.click(button);
    await waitFor(() => expect(core.called('money_undo')).toEqual([{ id: 1 }]));
    fireEvent.click(button);
    await act(async () => new Promise((done) => setTimeout(done, 0)));
    expect(core.called('money_undo')).toEqual([{ id: 1 }]);
    expect(core.called('undo_filing')).toEqual([]);
    await act(async () => release());
    await screen.findByText('Put back.');
    await waitFor(() => expect(filedSentence()).toContain('for ₱1,250.00.'));
    expect(core.called('money_undo')).toEqual([{ id: 1 }]);
    expect(core.called('undo_filing')).toEqual([]);
    expect(textbox(/^Name/).textContent).toBe('Coffee beans');
  });

  it('takes back one change when the Undo button is followed by Cmd+Z, and keeps the newer rename for Cmd+Z', async () => {
    const paper = fake(1, 'receipt', { date: '2026-04-17', store: 'Corner Shop' });
    paper.suggestion.money = read();
    const core = await openFiled(paper, 'Receipts');
    await waitFor(() => expect(filedSentence()).toContain('for ₱1,250.00.'));
    await saveAmount('1,300.50', '₱1,300.50');
    await renameTo(core, 'Coffee beans');
    const release = core.hold('money_undo');
    fireEvent.click(moneyUndoButton());
    await waitFor(() => expect(core.called('money_undo')).toEqual([{ id: 1 }]));
    await press('z', { metaKey: true });
    await act(async () => new Promise((done) => setTimeout(done, 0)));
    expect(core.called('undo_filing')).toEqual([]);
    expect(core.called('money_undo')).toEqual([{ id: 1 }]);
    await act(async () => release());
    await screen.findByText('Put back.');
    await waitFor(() => expect(filedSentence()).toContain('for ₱1,250.00.'));
    expect(core.called('undo_filing')).toEqual([]);
    expect(textbox(/^Name/).textContent).toBe('Coffee beans');

    await press('z', { metaKey: true });
    await waitFor(() => expect(core.called('undo_filing')).toEqual([{ id: 1 }]));
    expect(core.called('money_undo')).toEqual([{ id: 1 }]);
  });

  it('keeps Cmd+Z newest first with the keyboard on the money controls, then the money button still takes back the amount', async () => {
    const paper = fake(1, 'receipt', { date: '2026-04-17', store: 'Corner Shop' });
    paper.suggestion.money = read();
    const core = await openFiled(paper, 'Receipts');
    await waitFor(() => expect(filedSentence()).toContain('for ₱1,250.00.'));
    const originalName = textbox(/^Name/).textContent!;
    await saveAmount('1,300.50', '₱1,300.50');
    await renameTo(core, 'Coffee beans');
    const change = screen.getByRole('button', { name: 'PHP, money out. Change' });
    await act(async () => change.focus());
    await press('z', { metaKey: true });
    await waitFor(() => expect(core.called('undo_filing')).toEqual([{ id: 1 }]));
    expect(core.called('money_undo')).toEqual([]);
    await waitFor(() => expect(textbox(/^Name/).textContent).toBe(originalName));
    expect(filedSentence()).toContain('for ₱1,300.50.');

    fireEvent.click(moneyUndoButton());
    await waitFor(() => expect(core.called('money_undo')).toEqual([{ id: 1 }]));
    await waitFor(() => expect(filedSentence()).toContain('for ₱1,250.00.'));
    expect(core.called('undo_filing')).toEqual([{ id: 1 }]);
  });

  it('takes back only the latest amount when two amounts were saved before Undo and the button is used', async () => {
    const paper = fake(1, 'receipt', { date: '2026-04-17', store: 'Corner Shop' });
    paper.suggestion.money = read();
    const core = await openFiled(paper, 'Receipts');
    await waitFor(() => expect(filedSentence()).toContain('for ₱1,250.00.'));
    await saveAmount('1,300.50', '₱1,300.50');
    await typeAmount('2,000.00');
    await waitFor(() => expect(core.called('money_set')).toEqual([
      { id: 1, totalMinor: '130050' },
      { id: 1, totalMinor: '200000' },
    ]));
    await waitFor(() => expect(filedSentence()).toContain('for ₱2,000.00.'));

    fireEvent.click(moneyUndoButton());
    await waitFor(() => expect(core.called('money_undo')).toEqual([{ id: 1 }]));
    await waitFor(() => expect(filedSentence()).toContain('for ₱1,300.50.'));
    expect(core.called('money_undo')).toHaveLength(1);
    expect(document.querySelector('.money-said button')).toBeNull();
  });

  it('takes back only the latest amount when two amounts were saved before Undo and Cmd+Z is used', async () => {
    const paper = fake(1, 'receipt', { date: '2026-04-17', store: 'Corner Shop' });
    paper.suggestion.money = read();
    const core = await openFiled(paper, 'Receipts');
    await waitFor(() => expect(filedSentence()).toContain('for ₱1,250.00.'));
    await saveAmount('1,300.50', '₱1,300.50');
    await typeAmount('2,000.00');
    await waitFor(() => expect(core.called('money_set')).toEqual([
      { id: 1, totalMinor: '130050' },
      { id: 1, totalMinor: '200000' },
    ]));
    await waitFor(() => expect(filedSentence()).toContain('for ₱2,000.00.'));

    await press('z', { metaKey: true });
    await waitFor(() => expect(core.called('money_undo')).toEqual([{ id: 1 }]));
    await waitFor(() => expect(filedSentence()).toContain('for ₱1,300.50.'));
    expect(core.called('money_undo')).toHaveLength(1);
    expect(core.called('undo_filing')).toEqual([]);
    expect(document.querySelector('.money-said button')).toBeNull();
  });
});
