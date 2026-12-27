// The real PDF pages core: every read goes through the app's own commands by paper id.
// No window path is sent, and saving is not offered until the core can do it.
import { closePdfs, getPdfPageImage, listPdfs, openPdf } from '../../lib/ipc';
import type { PdfCore } from './core';

export function realCore(): PdfCore {
  return {
    listPdfs,
    openPdf,
    pageImage: (page, maxPx) => getPdfPageImage(page.paper, page.index, maxPx),
    closePdfs,
  };
}
