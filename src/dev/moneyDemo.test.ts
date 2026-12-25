import { moneyDemo } from './moneyDemo';

const hilltop = (date: string, minor: string, kind: 'bill' | 'receipt' = 'receipt') => [date, 'Hilltop Power', 'Utilities', minor, { kind }] as const;

it('asks about one payment only for papers that do agree, and names what they are', () => {
  const differing = moneyDemo([[...hilltop('2026-12-02', '12919')], [...hilltop('2026-12-10', '76271')]]);
  expect(differing.data.doubles).toEqual([]);

  const { data } = moneyDemo([[...hilltop('2026-12-02', '12919')], [...hilltop('2026-12-10', '184000', 'bill')], [...hilltop('2026-12-12', '184000')]]);
  expect(data.doubles).toMatchObject([{ ids: [7001, 7002], reason: 'Same shop, amount and reference HP-4471: a bill and a receipt.' }]);
});
