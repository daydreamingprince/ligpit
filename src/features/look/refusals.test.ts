import { describe, expect, it } from 'vitest';
import { movedButNotChecked, refusal } from './refusals';

describe('command refusals', () => {
  it('says when details matching is still under way', () => {
    expect(refusal('detailsWaiting', 'moved')).toBe(
      'Ligpit is still matching this paper to its details. Try again in a moment.',
    );
  });

  it('says nothing changed when the details could not be saved first', () => {
    expect(refusal('metadataFailed', 'renamed')).toBe('This file couldn’t be renamed, so it’s unchanged.');
    expect(refusal('metadataFailed', 'moved')).toBe('This file couldn’t be moved, so it’s unchanged.');
  });

  it('knows a file that moved back before something failed', () => {
    const message = "This file moved back, but Ligpit couldn't save its details.";
    expect(refusal('moveFailed', 'moved', message)).toBe(message);
  });

  it('keeps the engine sentence when the paper moved but a later check failed', () => {
    const message = "This file moved, but Ligpit couldn't finish checking it. Its details are saved.";
    expect(movedButNotChecked('moveFailed', message)).toBe(true);
    expect(refusal('moveFailed', 'moved', message)).toBe(message);
    expect(refusal('moveFailed', 'moved')).toContain('unchanged');
  });
});
