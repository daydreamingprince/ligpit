import { describe, expect, it } from 'vitest';
import { movedButNotChecked, refusal } from './refusals';

describe('command refusals', () => {
  it('says when details matching is still under way', () => {
    expect(refusal('detailsWaiting', 'moved')).toBe(
      'Ligpit is still matching this paper to its details. Try again in a moment.',
    );
  });

  it('says to update when a newer Ligpit saved the details', () => {
    expect(refusal('newerLigpit', 'moved')).toBe(
      'A newer Ligpit saved this paper’s details, so it’s unchanged. Update Ligpit to change it.',
    );
  });

  it('says nothing changed when the details could not be saved first', () => {
    expect(refusal('metadataFailed', 'renamed')).toBe('This file couldn’t be renamed, so it’s unchanged. Ligpit couldn’t save its details.');
    expect(refusal('metadataFailed', 'moved')).toBe('This file couldn’t be moved, so it’s unchanged. Ligpit couldn’t save its details.');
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

  it('says a failed detail save changes nothing unless the paper was turned', () => {
    expect(refusal('metadataFailed', 'moved')).toBe(
      'This file couldn’t be moved, so it’s unchanged. Ligpit couldn’t save its details.',
    );
    expect(refusal('metadataFailed', 'renamed')).toBe(
      'This file couldn’t be renamed, so it’s unchanged. Ligpit couldn’t save its details.',
    );
    expect(refusal('metadataFailed', 'turned')).toBe('This turn couldn’t be saved. Your file is unchanged. Try again.');
  });
});
