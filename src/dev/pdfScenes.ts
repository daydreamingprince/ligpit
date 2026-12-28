// Scenes for the PDF pages screens.
import type { Way } from '../features/pdftools/Entry';
import type { PretendOptions } from '../features/pdftools/pretend';

export interface PdfScene {
  title: string;
  start?: string[];
  /** Draws one of the ways in instead of the screen itself. */
  way?: Way;
  core?: PretendOptions;
}

export const PDF_SCENES: Record<string, PdfScene> = {
  pdf: { title: 'PDF pages: choose papers (boiler manual is damaged, meter log too long)' },
  'pdf-one': { title: 'PDF pages: 1 page', start: ['kettle'] },
  'pdf-12': { title: 'PDF pages: 12 pages, two papers joined', start: ['lease', 'power'] },
  'pdf-losses': { title: 'PDF pages: a filled form, what the new file will not have', start: ['form'] },
  'pdf-all-losses': { title: 'PDF pages: a PDF with everything to lose', start: ['deed'] },
  'pdf-200': { title: 'PDF pages: 200 pages', start: ['manual'] },
  'pdf-2000': { title: 'PDF pages: 2,000 pages', start: ['atlas'] },
  'pdf-mixed': { title: 'PDF pages: mixed page sizes', start: ['mixed'] },
  'pdf-locked': { title: 'PDF pages: a locked PDF (password: plum)', start: ['bank'] },
  'pdf-damaged': { title: 'PDF pages: a damaged page', start: ['scan'] },
  'pdf-refused': { title: 'PDF pages: remove a page, save, and it is refused', start: ['lease'], core: { refuse: 'removedContentRemains', slowMs: 600 } },
  'pdf-slow': { title: 'PDF pages: a save that takes long', start: ['manual'], core: { slowMs: 30_000 } },
  'pdf-disk-full': { title: 'PDF pages: the disk is full', start: ['lease'], core: { refuse: 'diskFull' } },
  'pdf-shared-font': { title: 'PDF pages: remove a page and save, letter shapes stay', start: ['form'], core: { fontWarning: true } },
  'pdf-moved': { title: 'PDF pages: a file was moved meanwhile', start: ['lease'], core: { refuse: 'fileMoved' } },
  'pdf-from-desk': { title: 'PDF pages: the way in from a PDF on the desk (drawing)', way: 'desk' },
  'pdf-from-filed': { title: 'PDF pages: the way in from a filed PDF (drawing)', way: 'filed' },
  'pdf-from-drop': { title: 'PDF pages: the way in from dropping several PDFs (drawing)', way: 'drop' },
};
