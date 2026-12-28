// What the screens ask of the core, and every way it can say no. The pretend core
// answers from drawings; the real core asks the app's own commands.
//
// Commands:
//   list_pdfs()                          -> PdfPaper[] (index only, counts unknown)
//   get_pdf_paper_states(ids)            -> PdfPaperState[] (shown rows, small groups)
//   open_pdf(id, password?)              -> OpenPdf
//   get_pdf_page_image(id, page, maxPx)  -> PNG bytes
//   save_pdfs(files: NewFile[], jobId)   -> names written; sends progress (jobId, done, total)
//   place_pdf_save(jobId)                -> names written, after a font warning kept the files aside
//   cancel_pdf_job(jobId)                -> nothing; save_pdfs then answers `cancelled`, or drops kept files
//   undo_pdf_save(jobId)                 -> names taken back
//   close_pdfs(ids)                      -> nothing; forgets passwords and frees memory
//
// What save_pdfs must hold to:
//   - writes new files only; a source file is never changed, and a taken name gets a number;
//   - writes every file or none, also when stopped or after a crash;
//   - reads each new file back and answers `removedContentRemains` instead of handing it over
//     when anything of a left-out page may still be in it;
//   - answers `fileMoved` when a source is gone or no longer the file that was opened;
//   - keeps every name and folder inside the vault, and passwords only in the open session;
//   - adds the new files to the index, with one undo that removes only what it wrote.
import { binName, words } from '../remove/words';

export interface PdfPaper {
  id: string;
  name: string;
  /** Folder inside the vault, as shown to the person. */
  folder: string;
  /** Unknown until a locked paper is opened. */
  pages: number | null;
  locked: boolean;
}

export interface PdfPaperState {
  id: string;
  pages: number | null;
  locked: boolean;
}

export interface PdfPage {
  paper: string;
  /** 0-based page in the original. */
  index: number;
  damaged: boolean;
}

/** What a paper has that a new file made from it will not. Web links are kept. */
export const LOSSES = {
  signature: 'The signature will not count.',
  filledFields: 'Typed form answers may be missing.',
  formFields: 'Fill-in boxes will stop working.',
  attachments: 'Attached files will be left behind.',
  notes: 'Notes on the pages will be gone.',
  bookmarks: 'Bookmarks will be gone.',
  jumpLinks: 'Links to other pages will not work.',
  tags: 'Screen readers will get less help.',
  password: 'It will have no password, so anyone with your folder can open it.',
} as const;
export type Loss = keyof typeof LOSSES;

/** Read before placing a new file whose letter shapes came from pages that were left out. */
export const FONT_WARNING_TEXT = 'The pages you left out are not in the new file, but letter shapes they used may be. With special tools, someone could sometimes work out a short code or a name.';
export const FONT_WARNING_ADVICE = 'If that matters, do not share the new file.';

export interface OpenPdf {
  pages: PdfPage[];
  /** Only what this paper really has. `password` is set when it was locked. */
  losses: Loss[];
}

export interface NewFile {
  name: string;
  folder: string;
  pages: { paper: string; index: number; turn: 0 | 90 | 180 | 270 }[];
}

export interface SaveJob {
  /** Names this save for progress, a font warning, a cancel or Undo. */
  id: string;
  signal: AbortSignal;
  /** Pages copied so far, of all the pages to copy. At done === total the check begins. */
  progress: (done: number, total: number) => void;
}

/** Every refusal code and the words the person reads. A command rejects with `{ code }`. */
export const REFUSALS = {
  // open_pdf
  wrongPassword: 'That password did not open it.',
  pdfNotOpened: 'Ligpit could not open this PDF just now. Try again. The file has not changed.',
  pdfUnreadable: 'This PDF is damaged and cannot be opened. The file has not changed.',
  pdfTooLarge: 'This PDF is bigger than 128 MB, so it cannot be opened here. The file has not changed.',
  pdfTooManyPages: 'This PDF has more than 5,000 pages, so it cannot be opened here. The file has not changed.',
  tooManyPdfsOpen: 'Too many PDFs are open here. Go back, choose fewer, and try again.',
  // open_pdf and save_pdfs
  fileMoved: 'A file was moved or changed since you chose it. Nothing was saved. Choose the papers again.',
  // save_pdfs
  needsFontWarning: 'Some letter shapes stay in the file.',
  removedContentRemains: 'Part of a page you left out may still be inside the new file, so Ligpit did not hand it over.',
  cannotRemoveSafely: 'Ligpit cannot remove pages from this PDF safely. Nothing was saved. Your PDF has not changed.',
  pageOutOfRange: "This page isn't in the file.",
  pageDamaged: 'A damaged page could not be copied. Nothing was saved. Remove that page and save again.',
  diskFull: 'The disk is full, so nothing was saved. Free some space, then save again.',
  cancelled: 'Cancelled. No new file was saved.',
  saveFailed: 'It could not be saved. No new file was made.',
  // session and command errors
  noVault: 'Choose a folder for your Vault first.',
  vaultMissing: "This Vault folder isn't available. Reconnect the drive or choose another folder.",
  vaultUnavailable: "This Vault couldn't be opened. Choose another folder.",
  vaultChanged: 'The Vault changed. Try again.',
  settingsUnreadable: "Settings couldn't be read. Choose a folder for your Vault.",
  indexFailed: "Ligpit couldn't update its list of your papers. Your files are safe in your folder.",
  readingFailed: "Text reading couldn't start.",
  internal: 'Something went wrong. Try again.',
  // undo_pdf_save
  undoUnavailable: "Couldn't undo. The file has since moved or changed, so it stays where it is.",
  get undoPartial() {
    return `Some new files were moved to the ${binName()}, but not all. Try Undo again for the rest.`;
  },
  get noTrash() {
    return words.noBin();
  },
  fileInUse: 'This file is open in another app. Close it and try again.',
  // The core says fileInUse; accept the shorter spelling too.
  inUse: 'This file is open in another app. Close it and try again.',
  moveFailed: words.failed,
} as const;
export type RefusalCode = keyof typeof REFUSALS;

/** The code of a rejection; anything unknown is read as `otherwise`. */
export function refusalCode(error: unknown, otherwise: RefusalCode): RefusalCode {
  const code = (error as { code?: unknown } | null)?.code;
  return typeof code === 'string' && Object.hasOwn(REFUSALS, code) ? (code as RefusalCode) : otherwise;
}

export type SavePdfs = (files: NewFile[], job?: SaveJob) => Promise<string[]>;

export interface PdfCore {
  listPdfs(): Promise<PdfPaper[]>;
  /** Looks at the files for the rows on screen now, in small groups. */
  paperStates?(ids: string[]): Promise<PdfPaperState[]>;
  openPdf(id: string, password?: string): Promise<OpenPdf>;
  /** A PNG of the page, no larger than maxPx on its long side. */
  pageImage(page: PdfPage, maxPx: number): Promise<ArrayBuffer>;
  /** Forgets passwords and frees memory for these papers. */
  closePdfs(ids: string[]): Promise<void>;
  /** Writes new files only, all or none. A taken name gets a number. Returns the names written.
   *  A stopped save leaves nothing behind and rejects with `cancelled`.
   *  When letter shapes from left-out pages stay, rejects with `needsFontWarning` and keeps
   *  the checked files aside for `placePdfSave` or `cancelPdfSave`. */
  savePdfs?: SavePdfs;
  /** Places the checked files kept aside after a font warning. Returns the names written. */
  placePdfSave?(jobId: string): Promise<string[]>;
  /** Drops files kept after a warning, or stops placing them. */
  cancelPdfSave?(jobId: string): Promise<void>;
  /** Takes a saved job's new files back. Returns the names taken back. */
  undoPdfSave?(jobId: string): Promise<string[]>;
}
