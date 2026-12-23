import { afterEach, describe, expect, it, vi } from 'vitest';
import { installFakeCore } from '../../dev/fakeCore';
import { fake, many } from '../../dev/papers';
import * as ipc from '../../lib/ipc';
import { createDeskStore } from './deskStore';

afterEach(() => {
  vi.restoreAllMocks();
});

const read = (path: string, state: 'done' | 'partial') => ({
  files: [{ relPath: path, state, detail: null }], total: 1, completed: 1, running: 0, queued: 0, waiting: 0, failed: 0,
});

describe('describing many papers at once', () => {
  it('uses one batch command when a folder opens with many papers, current paper first', async () => {
    const core = installFakeCore({ inbox: many(12) });
    const store = createDeskStore();
    await store.start();
    await vi.waitFor(() => expect(Object.keys(store.getState().suggestions)).toHaveLength(12));
    expect(core.called('suggest_file')).toHaveLength(0);
    const calls = core.called('describe_files');
    expect(calls).toHaveLength(1);
    const ids = calls[0]!.ids as number[];
    expect(ids).toHaveLength(12);
    expect(ids[0]).toBe(store.getState().currentId);
  });

  it('splits more than one hundred papers into sensible batches', async () => {
    const core = installFakeCore({ inbox: many(105) });
    const store = createDeskStore();
    await store.start();
    await vi.waitFor(() => expect(Object.keys(store.getState().suggestions)).toHaveLength(105), { timeout: 5_000 });
    const sizes = core.called('describe_files').map((call) => (call.ids as number[]).length);
    expect(sizes).toEqual([100, 5]);
    expect(core.called('suggest_file')).toHaveLength(0);
  });

  it('keeps going for the other papers when one description fails', async () => {
    const papers = many(6);
    installFakeCore({ inbox: papers });
    vi.spyOn(ipc, 'describeFiles').mockImplementation(async (wanted) => wanted.map((id) => {
      const paper = papers.find((entry) => entry.view.id === id)!;
      if (id === 3) {
        return { id, suggestion: null, error: { code: 'outsideVault', message: 'That file is outside the Vault.' } };
      }
      return { id, suggestion: paper.suggestion, error: null };
    }));
    const store = createDeskStore();
    await store.start();
    await vi.waitFor(() => expect(store.getState().suggestions[6]).toBeDefined());
    expect(store.getState().suggestions[3]).toBeUndefined();
    for (const id of [1, 2, 4, 5, 6]) expect(store.getState().suggestions[id]).toBeDefined();
    expect(store.getState().files).toHaveLength(6);
  });

  it('looks at the folder once when many papers in a batch are gone', async () => {
    const papers = many(20);
    const core = installFakeCore({ inbox: papers });
    let answer = () => {};
    const describe = vi.spyOn(ipc, 'describeFiles').mockImplementationOnce((wanted) => new Promise((resolve) => {
      answer = () => resolve(wanted.map((id) => ({ id, suggestion: null, error: { code: 'fileMissing', message: '' } })));
    }));
    const store = createDeskStore();
    await store.start();
    await vi.waitFor(() => expect(describe).toHaveBeenCalledTimes(1));
    const before = core.called('list_inbox').length;
    answer();
    await vi.waitFor(() => expect(core.called('list_inbox').length).toBeGreaterThan(before));
    await new Promise((done) => setTimeout(done, 20));
    expect(core.called('list_inbox')).toHaveLength(before + 1);
  });

  it('asks about papers in view first when the list of papers needing a look is open', async () => {
    const papers = [
      fake(1, 'receipt', { store: 'A', item: 'x', date: '2026-10-14', shelf: 'Receipts' }),
      fake(2, 'missing'),
      fake(3, 'receipt', { store: 'C', item: 'x', date: '2026-10-14', shelf: 'Receipts' }),
      fake(4, 'noText'),
      fake(5, 'receipt', { store: 'E', item: 'x', date: '2026-10-14', shelf: 'Receipts' }),
    ];
    const core = installFakeCore({ inbox: papers });
    const store = createDeskStore();
    await store.start();
    await vi.waitFor(() => expect(Object.keys(store.getState().suggestions)).toHaveLength(5));
    store.showGrid('look');
    store.turned(papers[0]!.view);
    await vi.waitFor(() => expect(core.called('describe_files')).toHaveLength(2));
    const ids = core.called('describe_files')[1]!.ids as number[];
    expect(ids.slice(0, 2).sort()).toEqual([2, 4]);
  });

  it('drops an old batch answer for a paper that changed and keeps typed words', async () => {
    const papers = many(6);
    installFakeCore({ inbox: papers });
    const pending: { ids: number[]; resolve: (entries: ipc.DescribedFile[]) => void }[] = [];
    vi.spyOn(ipc, 'describeFiles').mockImplementation((wanted) => new Promise((resolve) => {
      pending.push({ ids: [...wanted], resolve });
    }));
    const store = createDeskStore();
    await store.start();
    await vi.waitFor(() => expect(pending).toHaveLength(1));
    const ids = pending[0]!.ids;
    const oldEntries = ids.map((id) => ({
      id,
      suggestion: { ...papers.find((paper) => paper.view.id === id)!.suggestion, store: 'Old Shop' },
      error: null,
    }));
    store.edit(ids[1]!, { store: 'Typed Shop' });
    const first = papers.find((paper) => paper.view.id === ids[0])!;
    store.progress(read(first.view.path, 'partial'));
    await vi.waitFor(() => expect(store.getState().suggestions[ids[0]!]).toBeDefined());
    expect(store.paper(ids[1]!)?.store).toBe('Typed Shop');
    pending[0]!.resolve(oldEntries);
    await new Promise((done) => setTimeout(done, 20));
    expect(store.paper(ids[0]!)?.store).not.toBe('Old Shop');
    expect(store.paper(ids[1]!)?.store).toBe('Typed Shop');
    await vi.waitFor(() => expect(store.paper(ids[1]!)?.filename).toContain('Typed-Shop'));
  });
});
