import { describe, expect, it } from 'vitest';
import { readerNote } from './messages';

// Every reason the reader can give. Add to this list when the engine gains one.
const REASONS = [
  // ocr/queue.rs
  'waiting for this file to download',
  'some pages could not be read',
  'this paper had too much text to keep all of it',
  'page turned while reading',
  'file changed while reading',
  'this file could not be saved',
  'index is not available',
  'cancelled; queued for next start',
  // ocr/mod.rs
  'text reading is not available',
  'this file is too large to read',
  'this file could not be read',
  'text recognition failed',
  'text reading was cancelled',
  // decode.rs
  'this file could not be opened',
  'this file is not a supported image',
  'this file is not a readable image',
  'this image has no pixels',
  'this image has too many pixels',
  'Install HEIF Image Extensions and HEVC Video Extensions from the Microsoft Store to open this HEIC photo.',
  // pdf/mod.rs and pdf/worker.rs
  'this PDF needs its password',
  'this file is not a readable PDF',
  'page 3 is outside the 2 page(s) in this PDF',
  'render resolution must be greater than zero',
  'this PDF is too large to process',
  'the PDF page could not be rendered',
  'this PDF took too long to read',
  'the PDF reader stopped',
  'the application path has no parent directory',
  'the bundled PDFium library libpdfium.dylib was not found inside the app bundle',
  'the bundled PDFium library pdfium.dll was not found with the app or in the build folder',
  'the bundled PDFium library was not found inside the app bundle',
  'could not load the bundled PDFium library',
  'cannot locate the running application: os error 2',
  // commands/files.rs, for a saved state
  'This PDF needs its password.',
  "This file couldn't be read.",
  "Ligpit can't read this type of file.",
];

describe('the reader’s reasons', () => {
  it.each(REASONS)('are put in plain words: %s', (raw) => {
    const note = readerNote(raw, false)!;
    expect(note).not.toContain(raw);
    expect(note).toMatch(/^[A-Z].*\.$/);
  });

  it('never shows a reason it does not know, and says nothing when there is none', () => {
    expect(readerNote('os error 5 at C:\\x', false)).toMatch(/^Ligpit can’t read this yet\. Your file is safe\./);
    expect(readerNote(null)).toBeNull();
  });

  it('names a missing reading language on Windows only', () => {
    expect(readerNote('text reading is not available', true)).toContain('Windows Settings');
    expect(readerNote('text reading is not available', false)).not.toContain('Windows');
  });

  it('names both Windows extensions in the desk words for a HEIC photo', () => {
    const raw =
      'Install HEIF Image Extensions and HEVC Video Extensions from the Microsoft Store to open this HEIC photo.';
    expect(readerNote(raw, false)).toBe(
      'To read this HEIC photo, add HEIF Image Extensions and HEVC Video Extensions from the Microsoft Store, then open Ligpit again. You can also file it by hand.',
    );
  });

  it('has its own words for every known reason but the three that only need waiting', () => {
    const unknown = readerNote('?', false);
    const later = REASONS.filter((raw) => readerNote(raw, false) === unknown);
    expect(later).toEqual(['text reading is not available', 'text recognition failed', 'the PDF reader stopped']);
  });
});
