import { describe, expect, it, vi } from 'vitest';
import { installFakeCore } from '../../dev/fakeCore';
import { fake } from '../../dev/papers';
import { createDeskStore } from './deskStore';

describe('desk suggestions', () => {
  it('asks the second copy again after filing the first and shows the typed details', async () => {
    const first = fake(1, 'receipt', { store: 'Panday Supply', item: 'Groceries', date: '2026-10-14', shelf: 'Receipts' });
    const second = fake(2, 'receipt', { store: 'Panday Supply', item: 'Groceries', date: '2026-10-14', shelf: 'Receipts' });
    second.view.sha256 = first.view.sha256;
    const core = installFakeCore({ inbox: [first, second] });
    const store = createDeskStore();
    await store.start();
    await vi.waitFor(() => expect(store.current()?.ready).toBe(true));
    await vi.waitFor(() => expect(store.getState().suggestions[2]).toBeDefined());
    const before = core.called('suggest_file').filter((call) => call.id === 2).length;
    store.edit(1, { store: 'Tindahan' });
    store.file();
    await vi.waitFor(() => expect(core.filed).toHaveLength(1));
    await vi.waitFor(() => expect(store.paper(2)?.store).toBe('Tindahan'));
    expect(core.called('suggest_file').filter((call) => call.id === 2).length).toBeGreaterThan(before);
    expect(store.paper(2)?.filename).toContain('Tindahan');
    expect(store.paper(2)?.filename).not.toContain('Panday');
  });
});
