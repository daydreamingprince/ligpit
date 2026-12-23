import { describe, expect, it } from 'vitest';
import type { OcrProgress } from '../../lib/ipc';
import { useHasRead } from './useHasRead';

const progress = (completed: number): OcrProgress => ({ files: [], total: 1, completed, running: 0, queued: 0, waiting: 0, failed: 0 });

describe('useHasRead', () => {
  it('stays true once one reading has finished, whatever a later batch reports', () => {
    const session = {};
    expect(useHasRead(session, null)).toBe(false);
    expect(useHasRead(session, progress(0))).toBe(false);
    expect(useHasRead(session, progress(1))).toBe(true);
    expect(useHasRead(session, progress(0))).toBe(true);
    expect(useHasRead({}, progress(0))).toBe(false);
  });
});
