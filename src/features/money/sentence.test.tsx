import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { useState } from 'react';
import { fake, type FakePaper } from '../../dev/papers';
import type { AmountReading } from '../../lib/ipc';
import { buildPaper, editsForEngine, plainSentence, type Edits } from '../desk/paperModel';
import { Sentence } from '../desk/Sentence';

afterEach(cleanup);

const read: AmountReading = { totalMinor: '124000', currency: 'PHP', moneyDirection: 'out', amountNeedsCheck: false, currencyIsGuess: false };
const receipt = (money: Partial<AmountReading> = {}) => {
  const paper = fake(1, 'receipt');
  paper.suggestion.money = { ...read, ...money };
  return paper;
};

let edits: Edits = {};
function Harness({ paper }: { paper: FakePaper }) {
  const [held, setEdits] = useState<Edits>({});
  edits = held;
  const nothing = () => {};
  return (
    <Sentence paper={buildPaper(paper.view, paper.suggestion, held, false)} edits={held} menuOpen={false} nudge={false} slowRead={false}
      onEdit={(patch) => setEdits((e) => ({ ...e, ...patch }))} onRestore={setEdits}
      onShelf={nothing} onMenu={nothing} onByHand={nothing} onFile={nothing} onDone={nothing} />
  );
}
const sentence = () => document.querySelector('.sentence')!.textContent!.trim();
const amount = () => screen.getByRole('textbox', { name: /^Amount/ });
const type = (value: string) => {
  fireEvent.focus(amount());
  amount().textContent = value;
  fireEvent.input(amount());
  fireEvent.blur(amount());
};
const sent = (paper: FakePaper) => editsForEngine(buildPaper(paper.view, paper.suggestion, edits, false), edits);

it('says nothing about money for a paper with no amount, exactly as in 0.1.0', () => {
  const paper = receipt({ totalMinor: null, currency: null, moneyDirection: 'out', amountNeedsCheck: true, currencyIsGuess: false });
  const plain = fake(1, 'receipt');
  const sentenceOf = (one: FakePaper) => {
    const built = buildPaper(one.view, one.suggestion, {}, false);
    return { keys: built.keys, title: built.title, filename: built.filename, sentence: plainSentence(built) };
  };
  expect(sentenceOf(paper)).toEqual(sentenceOf(plain));
  render(<Harness paper={paper} />);
  expect(sentence()).not.toMatch(/amount|which currency/i);
  expect(screen.queryByRole('textbox', { name: /^Amount/ })).toBeNull();
  expect(screen.queryByRole('button', { name: /Which currency/ })).toBeNull();
  expect(sent(paper)).toEqual({ shelf: 'Receipts' });
  expect(screen.getByRole('button', { name: /File it/ }).getAttribute('aria-disabled')).toBe('false');
});

it('keeps every digit of a very large total in the sentence', () => {
  const paper = receipt({ totalMinor: '9223372036854775807', currency: 'PHP' });
  render(<Harness paper={paper} />);
  expect(amount().textContent).toBe('₱92,233,720,368,547,758.07');
  expect(sentence()).toContain('₱92,233,720,368,547,758.07.');
  expect(sent(paper)).toEqual({ shelf: 'Receipts' });
});

it('lets an emptied amount be filled in again or left empty', () => {
  const paper = receipt();
  render(<Harness paper={paper} />);
  type('');
  expect(amount().textContent).toBe('');
  expect(sentence()).toContain('for .');
  expect(sent(paper)).toMatchObject({ totalMinor: '' });
  expect(sent(paper).currency).toBeUndefined();
  type('12.50');
  expect(amount().textContent).toBe('₱12.50');
  expect(sent(paper)).toMatchObject({ totalMinor: '1250' });
  expect(sent(paper).currency).toBeUndefined();
  type('');
  expect(sent(paper)).toMatchObject({ totalMinor: '' });
  expect(sent(paper).currency).toBeUndefined();
});

it('says the amount in the sentence, and sends nothing the person did not change', () => {
  const paper = receipt();
  render(<Harness paper={paper} />);
  expect(sentence()).toContain('bought 18 Dec 2026 for ₱1,240.00.');
  expect(sent(paper)).toEqual({ shelf: 'Receipts' });
});

it('takes a typed amount as whole smallest units', () => {
  const paper = receipt();
  render(<Harness paper={paper} />);
  type('1,300.5');
  expect(amount().textContent).toBe('₱1,300.50');
  expect(sent(paper)).toMatchObject({ totalMinor: '130050' });
  expect(sent(paper).currency).toBeUndefined();
});

it('sends no currency when only the amount is typed, so a shop is not remembered by accident', () => {
  const clear = receipt();
  render(<Harness paper={clear} />);
  type('12.50');
  expect(sent(clear)).toEqual({ shelf: 'Receipts', totalMinor: '1250' });
  cleanup();
  const guessed = receipt({ currency: 'USD', currencyIsGuess: true, totalMinor: '124000' });
  render(<Harness paper={guessed} />);
  type('12.50');
  expect(sent(guessed)).toEqual({ shelf: 'Receipts', totalMinor: '1250' });
});

it('puts the old amount back when the typed one cannot be read', () => {
  render(<Harness paper={receipt()} />);
  type('about ten');
  expect(amount().textContent).toBe('₱1,240.00');
  expect(screen.getByText(/can’t read that amount/)).toBeTruthy();
});

it.each([{ currency: null }, { currency: 'USD', currencyIsGuess: true }])('asks which currency and never assumes it (%o)', (money) => {
  const paper = receipt(money);
  render(<Harness paper={paper} />);
  expect(sentence()).toContain('for 1,240.00 which currency?.');
  expect(screen.getByText('This paper doesn’t say which currency. Choose it, or file it without one.')).toBeTruthy();
  fireEvent.click(screen.getByRole('button', { name: 'Which currency? Choose' }));
  expect(document.querySelector('[role="dialog"] [aria-pressed="true"]:not(.cur-way button)')).toBeNull();
  fireEvent.click(screen.getByRole('button', { name: /^JPY/ }));
  expect(sentence()).toContain('for ¥1,240.');
  expect(sent(paper)).toMatchObject({ totalMinor: '1240', currency: 'JPY' });
});

// A guessed currency arrives in hundredths; agreeing to it moves the point.
it.each([['JPY', '150000', '1500', '¥1,500.'], ['KWD', '1250', '12500', 'KWD 12.500.']])('keeps the places of a guessed %s when the person agrees', (code, read, minor, shown) => {
  const paper = receipt({ currency: code, totalMinor: read, currencyIsGuess: true });
  render(<Harness paper={paper} />);
  fireEvent.click(screen.getByRole('button', { name: 'Which currency? Choose' }));
  fireEvent.click(screen.getByRole('button', { name: new RegExp(`^${code}`) }));
  expect(sentence()).toContain(shown);
  expect(sent(paper)).toMatchObject({ totalMinor: minor, currency: code });
});

it('gives the keyboard back to the button when the menu is closed with Escape', async () => {
  render(<Harness paper={receipt()} />);
  const button = screen.getByRole('button', { name: 'PHP, money out. Change' });
  fireEvent.click(button);
  fireEvent.keyDown(screen.getByRole('dialog'), { key: 'Escape' });
  expect(screen.queryByRole('dialog')).toBeNull();
  await vi.waitFor(() => expect(document.activeElement).toBe(button));
});

it('marks a doubtful amount like a doubtful date', () => {
  render(<Harness paper={receipt({ amountNeedsCheck: true })} />);
  expect(screen.getByRole('textbox', { name: 'Amount, please check' }).className).toContain('doubt');
});

it('can say the money came in, or that it is not a payment', () => {
  const paper = receipt();
  render(<Harness paper={paper} />);
  fireEvent.click(screen.getByRole('button', { name: 'PHP, money out. Change' }));
  fireEvent.click(screen.getByRole('button', { name: 'Money in' }));
  expect(sentence()).toContain('It is money in: ₱1,240.00.');
  expect(sent(paper).moneyDirection).toBe('in');
  fireEvent.click(screen.getByRole('button', { name: 'PHP, money in. Change' }));
  fireEvent.click(screen.getByRole('button', { name: 'Not a payment' }));
  expect(sentence()).toContain('It isn’t a payment.');
});

it('starts the currency menu on the first currency, a guess, or the known one', () => {
  const cases = [
    { money: { currency: null }, trigger: 'Which currency? Choose', first: 'PHP' },
    { money: { currency: 'USD', currencyIsGuess: true }, trigger: 'Which currency? Choose', first: 'USD' },
    { money: { currency: 'JPY' }, trigger: 'JPY, money out. Change', first: 'JPY' },
    { money: { currency: 'KWD' }, trigger: 'KWD, money out. Change', first: 'KWD' },
  ] as const;
  for (const one of cases) {
    render(<Harness paper={receipt(one.money)} />);
    fireEvent.click(screen.getByRole('button', { name: one.trigger }));
    expect(screen.getByRole('dialog').querySelector(`button[data-code="${one.first}"]`)).toHaveFocus();
    cleanup();
  }
});

it('marks the currency menu as a modal dialog', () => {
  render(<Harness paper={receipt()} />);
  fireEvent.click(screen.getByRole('button', { name: 'PHP, money out. Change' }));
  expect(screen.getByRole('dialog')).toHaveAttribute('aria-modal', 'true');
});

it('announces an amount it cannot read', () => {
  render(<Harness paper={receipt()} />);
  type('about ten');
  const words = screen.getByText(/can’t read that amount/);
  expect(words.closest('[role="alert"]')).not.toBeNull();
});
