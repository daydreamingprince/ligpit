import { formatMoney, parseTyped, toDecimal, toMinor } from './money';

describe('amounts', () => {
  it('keeps every digit of a very large amount', () => {
    expect(formatMoney(9223372036854775807n, 'PHP')).toBe('₱92,233,720,368,547,758.07');
    expect(toMinor('92233720368547758.07', 2).minor).toBe(9223372036854775807n);
  });
  it('handles no cents, three places, refunds and amounts under one', () => {
    expect(formatMoney(12800n, 'JPY')).toBe('¥12,800');
    expect(formatMoney(1234n, 'KWD')).toBe('KWD 1.234');
    expect(formatMoney(-12500n, 'PHP')).toBe('−₱125.00');
    expect(toDecimal(-5n, 2)).toBe('-0.05');
    expect(toMinor('1.50', 0)).toEqual({ minor: 1n, exact: false });
  });
  it.each([
    ['1,240.00', 'PHP', '1240.00', null],
    ['₱ 1,240', null, '1240.00', 'PHP'],
    ['12,5', 'EUR', '12.50', null],
    ['usd 7', 'PHP', '7.00', 'USD'],
    ['$7', 'PHP', '7.00', null],
    ['(45.10)', 'USD', '-45.10', null],
    ['500', 'JPY', '500', null],
  ])('reads %s', (text, current, decimal, currency) => {
    expect(parseTyped(text, current)).toEqual({ decimal, currency });
  });
  it.each([['abc', 'PHP'], ['1.234', 'PHP'], ['1.5', 'JPY'], ['', 'PHP'], ['99999999999999999999', 'PHP']])('refuses %s', (text, current) => {
    expect(parseTyped(text, current)).toBeNull();
  });
});

it('keeps asking when a typed amount has only a pound sign', () => {
  expect(parseTyped('£12.50', null)).toEqual({ decimal: '12.50', currency: null });
  expect(parseTyped('GBP 12.50', null)).toEqual({ decimal: '12.50', currency: 'GBP' });
});
