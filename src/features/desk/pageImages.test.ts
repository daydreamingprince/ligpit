import { afterEach, describe, expect, it, vi } from 'vitest';
import * as ipc from '../../lib/ipc';
import { forgetPages, loadPage, peekPage } from './pageImages';

afterEach(() => {
  forgetPages();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe('page pictures', () => {
  it('keeps no more than its limit, even of pictures still waiting when pushed out', async () => {
    const answers: (() => void)[] = [];
    vi.spyOn(ipc, 'getPageImage').mockImplementation(() => new Promise((resolve) => answers.push(() => resolve(new ArrayBuffer(1)))));
    vi.stubGlobal('createImageBitmap', async () => ({ width: 1, height: 1 }));
    const keys = Array.from({ length: 10 }, (_, i) => `page${i}`);
    const all = keys.map((key, i) => loadPage(key, i, 1800));
    for (let done = 0; done < 10; done += 1) {
      await vi.waitFor(() => expect(answers.length).toBeGreaterThan(done));
      answers[done]!();
    }
    await Promise.all(all);
    expect(keys.filter((key) => peekPage(key, 1800))).toHaveLength(6);
  });
});
