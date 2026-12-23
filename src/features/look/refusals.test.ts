import { describe, expect, it } from 'vitest';
import { movedButNotChecked, refusal } from './refusals';

describe('command refusals', () => {
  it('says when details matching is still under way', () => {
    expect(refusal('detailsWaiting', 'moved')).toBe(
      'Ligpit is still matching this paper to its details. Try again in a moment.',
    );
  });

  it('keeps the engine sentence when the paper moved but a later check failed', () => {
    const message = "This file moved, but Ligpit couldn't finish checking it. Its details are saved.";
    expect(movedButNotChecked('moveFailed', message)).toBe(true);
    expect(refusal('moveFailed', 'moved', message)).toBe(message);
    expect(refusal('moveFailed', 'moved')).toContain('unchanged');
  });
});
