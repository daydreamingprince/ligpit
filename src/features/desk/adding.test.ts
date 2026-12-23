import { afterEach, describe, expect, it, vi } from 'vitest';
import { installFakeCore } from '../../dev/fakeCore';
import { createDeskStore } from './deskStore';

afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe('adding files', () => {
  it('shows the plain line only after half a second, updates it in place, and announces start and end once', async () => {
    const core = installFakeCore({ inbox: [] });
    const store = createDeskStore();
    await store.start();
    vi.useFakeTimers();
    const release = core.hold('import_paths');
    const paths = Array.from({ length: 10 }, (_, i) => `/made-up/drop/p-${i}.png`);
    const adding = store.add(paths);
    store.importProgress({ done: 3, total: 10 });
    expect(store.getState().adding).toEqual({ done: 3, total: 10 });
    expect(store.getState().addingShown).toBe(false);
    vi.advanceTimersByTime(499);
    expect(store.getState().addingShown).toBe(false);
    vi.advanceTimersByTime(1);
    expect(store.getState().addingShown).toBe(true);
    const started = store.getState().announcement;
    expect(started.text).toBe('Adding 10 files…');
    store.importProgress({ done: 7, total: 10 });
    expect(store.getState().adding).toEqual({ done: 7, total: 10 });
    expect(store.getState().announcement).toEqual(started);
    vi.useRealTimers();
    release();
    await adding;
    expect(store.getState().adding).toBeNull();
    expect(store.getState().addingShown).toBe(false);
    expect(store.getState().announcement.text).toContain('Added 10 papers');
  });

  it('does not flash the line for a small drop', async () => {
    const core = installFakeCore({ inbox: [] });
    const store = createDeskStore();
    await store.start();
    const release = core.hold('import_paths');
    const adding = store.add(['/made-up/drop/one.png']);
    store.importProgress({ done: 1, total: 1 });
    release();
    await adding;
    expect(store.getState().addingShown).toBe(false);
    expect(store.getState().adding).toBeNull();
  });
});
