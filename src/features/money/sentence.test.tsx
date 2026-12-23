import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { useState } from 'react';
import { fake, type FakePaper } from '../../dev/papers';
import type { AmountReading } from '../../lib/ipc';
import { buildPaper, editsForEngine, type Edits } from '../desk/paperModel';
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
  expect(sent(paper)).toMatchObject({ totalMinor: '130050', currency: 'PHP' });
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
  expect(sentence()).toContain('for 1,240.00which currency?.');
  fireEvent.click(screen.getByRole('button', { name: 'Which currency? Choose' }));
  expect(document.querySelector('[role="dialog"] [aria-pressed="true"]:not(.cur-way button)')).toBeNull();
  fireEvent.click(screen.getByRole('button', { name: /^JPY/ }));
  expect(sentence()).toContain('for ¥1,240.');
  expect(sent(paper)).toMatchObject({ totalMinor: '1240', currency: 'JPY' });
});

it.each([['JPY', '1500', '¥1,500.'], ['KWD', '12500', 'KWD 12.500.']])('keeps the places of a guessed %s when the person agrees', (code, minor, shown) => {
  const paper = receipt({ currency: code, totalMinor: minor, currencyIsGuess: true });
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
