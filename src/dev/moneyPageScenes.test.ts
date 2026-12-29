import { demo } from './moneyPageScenes';

it('remembers a direction answer beside shop terms and keeps a refund paper to itself', async () => {
  const terms = demo([['2026-12-01', 'Pine Mart', 'No refunds', '4500']]);
  const saved = await terms.core.set(7000, { moneyDirection: 'in' }) as {
    directionSaved?: { direction: string; name: string };
  };
  expect(saved.directionSaved).toEqual({ direction: 'in', name: 'Pine Mart' });

  const refund = demo([['2026-12-01', 'Cedar Market', 'Return slip', '4500']]);
  const refundSaved = await refund.core.set(7000, { moneyDirection: 'in' }) as {
    directionSaved?: { direction: string; name: string };
  };
  expect(refundSaved.directionSaved).toBeUndefined();
});
