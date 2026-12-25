import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { clearMocks } from '@tauri-apps/api/mocks';
import { installFakeCore } from '../../dev/fakeCore';
import { moneyDemo } from '../../dev/moneyDemo';
import { MoneyPage } from './MoneyPage';

afterEach(() => {
  cleanup();
  clearMocks();
});

const open = async (money = moneyDemo(), onLook = vi.fn(), onBack = vi.fn()) => {
  const core = installFakeCore({ money });
  render(<MoneyPage onLook={onLook} onBack={onBack} />);
  await screen.findByRole('article', { name: /December 2026/ });
  // The page listens for keys just after it draws, so let that happen before a test presses one.
  await act(async () => {});
  return { core, onLook, onBack };
};
const press = (key: string) => fireEvent.keyDown(window, { key });

it('brings out the paper behind a line, and Escape puts it back before leaving', async () => {
  const { onBack, onLook } = await open();
  fireEvent.click(screen.getByRole('button', { name: /^Kopi Alon, ₱?285\.00/ }));
  fireEvent.click(await screen.findByRole('button', { name: /Look closer at Kopi Alon/ }));
  expect(onLook).toHaveBeenCalledWith(expect.any(Number));
  press('Escape');
  expect(screen.queryByRole('button', { name: /Look closer/ })).toBeNull();
  expect(onBack).not.toHaveBeenCalled();
  press('Escape');
  expect(onBack).toHaveBeenCalled();
});

it('asks for a missing currency, counts the answer, and takes it back', async () => {
  const { core } = await open();
  fireEvent.click(screen.getByRole('button', { name: 'Philippine Peso' }));
  fireEvent.click(await screen.findByRole('button', { name: 'Undo PHP for Corner Hardware Uno' }));
  expect(core.called('money_set_currency').map((a) => a.currency)).toEqual(['PHP', null]);
  expect(await screen.findByRole('heading', { name: 'Which currency?' })).toBeTruthy();
});

it('takes back the answer before with the keyboard, after one was undone on the receipt', async () => {
  const { core } = await open();
  fireEvent.click(screen.getByRole('button', { name: 'Philippine Peso' }));
  fireEvent.click(screen.getByRole('button', { name: 'Yes, count it once' }));
  fireEvent.click(await screen.findByRole('button', { name: /^Undo the answer about/ }));
  fireEvent.keyDown(window, { key: 'z', metaKey: true });
  expect(core.called('money_set_currency').map((a) => a.currency)).toEqual(['PHP', null]);
});

it('waits for an answer about a possible double', async () => {
  const { core } = await open();
  expect(screen.getByRole('button', { name: /includes a possible double, ₱11,780\.15/ })).toBeTruthy();
  fireEvent.click(screen.getByRole('button', { name: 'Yes, count it once' }));
  expect(await screen.findByRole('button', { name: /^Total in Philippine Peso, ₱8,100\.15/ })).toBeTruthy();
  expect(core.called('money_decide_double')[0]!.decision).toBe('same');
});

it('changes month, hides amounts and shows the year', async () => {
  await open();
  press('ArrowRight');
  expect(screen.getByText('No papers dated January 2027.')).toBeTruthy();
  press('ArrowLeft');
  press('h');
  expect(document.body.textContent).not.toContain('₱11,780.15');
  press('h');
  press('y');
  expect(screen.getByRole('button', { name: /^December, ₱11,780\.15/ })).toBeTruthy();
  fireEvent.click(screen.getByRole('button', { name: 'Show as table' }));
  expect(screen.getByRole('table')).toBeTruthy();
});

it('opens on where the money went, one total for each currency and never one sum', async () => {
  await open();
  const went = within(screen.getByRole('group', { name: 'Where it went' }));
  for (const name of ['Philippine Peso', 'US Dollar', 'Euro']) expect(went.getByText(name)).toBeTruthy();
  expect(went.getAllByText(/^(Most|All) on /)).toHaveLength(3);
});

it('asks about three papers with no currency at a time, and says how many wait', async () => {
  await open(moneyDemo(Array.from({ length: 5 }, (_, i) => ['2026-12-05', `Stall ${i + 1}`, 'Food', '1000', { currency: null }])));
  expect(screen.getAllByRole('heading', { name: 'Which currency?' })).toHaveLength(3);
  expect(screen.getByText('2 more after these.')).toBeTruthy();
});

it('says what to do when nothing is filed', async () => {
  await open(moneyDemo([]));
  expect(screen.getByText(/Drop a receipt or bill/)).toBeTruthy();
});
