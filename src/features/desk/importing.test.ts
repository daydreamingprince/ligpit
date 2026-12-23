import { afterEach, describe, expect, it, vi } from 'vitest';
import { installFakeCore } from '../../dev/fakeCore';
import { fake } from '../../dev/papers';
import * as ipc from '../../lib/ipc';
import { createDeskStore } from './deskStore';

afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

function imported(source: string, path: string, id: number): ipc.ImportedFile {
  return {
    sourceName: source, status: 'imported', path, duplicateOf: null, id, code: null, message: null,
  };
}

describe('adding many files', () => {
  it('puts already-copied papers on the desk while the rest are still copying', async () => {
    const core = installFakeCore({ inbox: [], importDelayMs: 30 });
    const store = createDeskStore();
    await store.start();
    const stop = await ipc.onImportProgress(store.importProgress);
    const adding = store.add(Array.from({ length: 8 }, (_, i) => `/made-up/drop/p-${i}.png`));
    await vi.waitFor(() => {
      const count = store.getState().files.length;
      expect(count).toBeGreaterThan(0);
      expect(count).toBeLessThan(8);
    }, { timeout: 2_000, interval: 10 });
    expect(store.getState().adding).not.toBeNull();
    await adding;
    stop();
    expect(store.getState().files).toHaveLength(8);
    expect(store.getState().adding).toBeNull();
    expect(core.called('list_inbox').length).toBeGreaterThan(1);
  });

  it('lets a second drop wait its turn and counts it into the same line', async () => {
    installFakeCore({ inbox: [] });
    const pending: { paths: string[]; resolve: (results: ipc.ImportedFile[]) => void }[] = [];
    vi.spyOn(ipc, 'importPaths').mockImplementation((paths) => new Promise((resolve) => {
      pending.push({ paths: [...paths], resolve });
    }));
    const store = createDeskStore();
    await store.start();
    vi.useFakeTimers();
    const first = store.add(['/drop/a.png', '/drop/b.png']);
    const second = store.add(['/drop/c.png']);
    expect(pending).toHaveLength(1);
    expect(pending[0]!.paths).toEqual(['/drop/a.png', '/drop/b.png']);
    store.importProgress({ done: 1, total: 2 });
    expect(store.getState().adding).toEqual({ done: 1, total: 3 });
    vi.advanceTimersByTime(500);
    expect(store.getState().addingShown).toBe(true);
    expect(store.getState().announcement.text).toBe('Adding 3 files…');
    vi.useRealTimers();
    pending[0]!.resolve([
      imported('a.png', 'Inbox/a.png', 901),
      imported('b.png', 'Inbox/b.png', 902),
    ]);
    await vi.waitFor(() => expect(pending).toHaveLength(2));
    expect(pending[1]!.paths).toEqual(['/drop/c.png']);
    expect(store.getState().adding).toEqual({ done: 2, total: 3 });
    expect(store.getState().addingShown).toBe(true);
    pending[1]!.resolve([imported('c.png', 'Inbox/c.png', 903)]);
    await Promise.all([first, second]);
    expect(store.getState().adding).toBeNull();
    expect(store.getState().addingShown).toBe(false);
    expect(store.getState().announcement.text).toContain('Added 1 paper to your desk');
  });

  it('clears the line and ignores the old answer when the folder changes', async () => {
    const core = installFakeCore({ inbox: [] });
    const pending: { resolve: (results: ipc.ImportedFile[]) => void }[] = [];
    vi.spyOn(ipc, 'importPaths').mockImplementation(() => new Promise((resolve) => {
      pending.push({ resolve });
    }));
    const store = createDeskStore();
    await store.start();
    vi.useFakeTimers();
    const adding = store.add(['/drop/a.png']);
    store.importProgress({ done: 0, total: 1 });
    vi.advanceTimersByTime(500);
    expect(store.getState().addingShown).toBe(true);
    vi.useRealTimers();
    await store.open();
    expect(store.getState().adding).toBeNull();
    expect(store.getState().addingShown).toBe(false);
    pending[0]!.resolve([imported('a.png', 'Inbox/a.png', 901)]);
    await adding;
    expect(store.getState().adding).toBeNull();
    expect(store.getState().addingShown).toBe(false);
    expect(store.getState().notice).toBeNull();
    expect(core.called('list_inbox').length).toBeGreaterThan(1);
  });

  it('keeps the files that were added and clears the line when a copy fails halfway', async () => {
    const core = installFakeCore({ inbox: [] });
    const paper = fake(77, 'receipt');
    core.add(paper);
    vi.spyOn(ipc, 'importPaths').mockResolvedValueOnce([
      imported('ok.png', paper.view.path, 77),
      {
        sourceName: 'half.png', status: 'notAdded', path: null, duplicateOf: null, id: null,
        code: 'copyFailed', message: 'The disk is full.',
      },
    ]);
    const store = createDeskStore();
    await store.start();
    vi.useFakeTimers();
    const adding = store.add(['/drop/ok.png', '/drop/half.png']);
    store.importProgress({ done: 1, total: 2 });
    vi.advanceTimersByTime(500);
    expect(store.getState().addingShown).toBe(true);
    vi.useRealTimers();
    await adding;
    expect(store.getState().files.map((file) => file.id)).toEqual([77]);
    expect(store.getState().notice?.lines.join(' ')).toContain('half.png couldn’t be copied');
    expect(store.getState().adding).toBeNull();
    expect(store.getState().addingShown).toBe(false);
  });
});
