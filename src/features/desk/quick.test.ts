import { afterEach, describe, expect, it, vi } from 'vitest';
import { installFakeCore } from '../../dev/fakeCore';
import { fake } from '../../dev/papers';
import { createDeskStore } from './deskStore';

afterEach(() => {
  vi.restoreAllMocks();
});

describe('a big desk stays quick', () => {
  it('does not ask about papers again when See all opens or while typing in the sentence', async () => {
    const core = installFakeCore({
      inbox: Array.from({ length: 500 }, (_, index) => fake(index + 1, 'receipt')),
    });
    const store = createDeskStore();
    await store.start();
    await vi.waitFor(() => expect(Object.keys(store.getState().suggestions)).toHaveLength(500), { timeout: 5_000 });
    const before = {
      describe: core.called('describe_files').length,
      suggest: core.called('suggest_file').length,
    };
    const other = store.paper(2);

    store.showGrid('all');
    await Promise.resolve();
    store.showDesk();
    expect(core.called('describe_files')).toHaveLength(before.describe);
    expect(core.called('suggest_file')).toHaveLength(before.suggest);

    store.edit(1, { store: 'Typed Shop' });
    await vi.waitFor(() => expect(store.paper(1)?.store).toBe('Typed Shop'));
    expect(core.called('describe_files')).toHaveLength(before.describe);
    expect(core.called('suggest_file')).toHaveLength(before.suggest + 1);
    expect(core.called('suggest_file').at(-1)?.id).toBe(1);
    expect(store.paper(2)).toBe(other);
  });
});
