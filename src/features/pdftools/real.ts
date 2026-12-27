// The real PDF pages core: every read and save goes through the app's own commands by paper id.
// No window path is sent.
import {
  cancelPdfJob,
  closePdfs,
  getPdfPageImage,
  getPdfPaperStates,
  listPdfs,
  onPdfSaveProgress,
  openPdf,
  placePdfSave,
  savePdfs as savePdfsCommand,
  undoPdfSave,
} from '../../lib/ipc';
import type { PdfCore, SavePdfs } from './core';

let fallbackJobs = 0;
const fallbackJobId = () => `pdf-save-${Date.now().toString(36)}-${++fallbackJobs}`;

export function realCore(): PdfCore {
  const savePdfs: SavePdfs = async (files, job) => {
    const id = job?.id ?? fallbackJobId();
    let unlisten: (() => void) | undefined;
    if (job) {
      unlisten = await onPdfSaveProgress((progress) => {
        if (progress.jobId === id) job.progress(progress.done, progress.total);
      });
    }
    const stop = () => {
      if (job) void cancelPdfJob(id).catch(() => undefined);
    };
    if (job?.signal.aborted) stop();
    else job?.signal.addEventListener('abort', stop, { once: true });
    try {
      return await savePdfsCommand(files, id);
    } finally {
      job?.signal.removeEventListener('abort', stop);
      unlisten?.();
    }
  };
  return {
    listPdfs,
    paperStates: getPdfPaperStates,
    openPdf,
    pageImage: (page, maxPx) => getPdfPageImage(page.paper, page.index, maxPx),
    closePdfs,
    savePdfs,
    placePdfSave,
    cancelPdfSave: cancelPdfJob,
    undoPdfSave,
  };
}
